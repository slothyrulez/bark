mod common;

use common::Handed;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::slice::from_ref;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use bark_proto::{
    AgentName, Draft, End, Load, MachineKey, MailboxId, MessageId, NAME_MAX, Origin, Refusal,
    SessionName, SigningKey, Text, Verified,
};
use bark_store::{
    Acked, Anew, Comer, Limits, Part, Receipt, Received, Renamed, Store, StoreError, StoreKey,
    title_name,
};
use tempfile::TempDir;

const LIMITS: Limits = Limits {
    message_bytes: 100,
    // Messages from another machine fill at most 2.
    mailbox_messages: 4,
};
const DAY: Duration = Duration::from_secs(24 * 60 * 60);
const HOUR: Duration = Duration::from_secs(60 * 60);
const MOMENT: Duration = Duration::from_millis(1);
const UNKNOWN: Received = Received::Refused(Refusal::UnknownRecipient);

struct Node {
    store: Store,
    time: Arc<Mutex<SystemTime>>,
    path: PathBuf,
    _folder: TempDir,
}

impl Node {
    async fn new() -> Self {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("bark.db");
        let time = Arc::new(Mutex::new(SystemTime::UNIX_EPOCH + DAY * 1000));
        Self {
            store: open(&path, &time).await,
            time,
            path,
            _folder: folder,
        }
    }

    /// As after a restart: no session is live until it comes back.
    async fn reopen(self) -> Self {
        let Self {
            store,
            time,
            path,
            _folder,
        } = self;
        drop(store);
        Self {
            store: open(&path, &time).await,
            time,
            path,
            _folder,
        }
    }

    async fn wait(&mut self, time: Duration) {
        *self.time.lock().unwrap() += time;
        self.store.sweep().await.unwrap();
    }

    async fn enter(&mut self, folder: &str) -> String {
        let name = self.store.enter(Path::new(folder), None).await.unwrap();
        name.to_string()
    }

    /// A session that says which conversation it goes on with.
    async fn resume(&mut self, folder: &str, conversation: &str) -> String {
        self.comes(folder, Some(conversation), None, &[]).await
    }

    /// The same in this window, while the sessions of these mailboxes run.
    async fn comes(
        &mut self,
        folder: &str,
        conversation: Option<&str>,
        process: Option<&str>,
        held: &[&str],
    ) -> String {
        let held: Vec<_> = held.iter().copied().map(name).collect();
        let last = self.store.processes().await.unwrap().into_iter();
        let last = last.filter(|(_, its)| Some(its.as_str()) == process);
        let own: Vec<_> = last.map(|(name, _)| name).collect();
        let comer = Comer {
            conversation,
            own: &own,
            process,
            held: &held,
            ..Comer::default()
        };
        let entered = self.store.enter_as(Path::new(folder), &comer).await;
        entered.unwrap().to_string()
    }

    /// Its hook says that it goes on with this conversation.
    async fn goes_on(&mut self, own: &str, conversation: &str, held: &[&str]) -> Option<String> {
        let held: Vec<_> = held.iter().copied().map(name).collect();
        let own = name(own);
        let went = self
            .store
            .goes_on(&own, conversation, &held, "ended", true)
            .await;
        went.unwrap().map(|name| name.to_string())
    }

    /// A session that had a mailbox before, and still knows its name.
    async fn come_back(&mut self, folder: &str, before: &str) -> String {
        let before = name(before);
        let name = self.store.enter(Path::new(folder), Some(&before)).await;
        name.unwrap().to_string()
    }

    async fn notices(&mut self, mailbox: &str) -> usize {
        self.store
            .notices(&name(mailbox), usize::MAX)
            .await
            .unwrap()
            .notices
            .len()
    }

    async fn leave(&mut self, mailbox: &str) {
        self.store.leave(&name(mailbox)).await.unwrap();
    }

    async fn rename(&mut self, from: &str, to: &str) -> Renamed {
        self.store.rename(&name(from), &name(to)).await.unwrap()
    }

    async fn entitle(&mut self, own: &str, title: &str) -> Option<String> {
        self.entitle_as(own, title, true).await
    }

    async fn entitle_as(&mut self, own: &str, title: &str, hears: bool) -> Option<String> {
        let named = self.store.entitle(&name(own), title, hears).await;
        named.unwrap().map(|name| name.to_string())
    }

    async fn leads_to(&self, one: &str, other: &str) -> bool {
        let [one, other] = [one, other].map(name);
        let one = self.store.leads_to(&one).await.unwrap();
        one.is_some() && one == self.store.leads_to(&other).await.unwrap()
    }

    async fn id(&self, mailbox: &str) -> MailboxId {
        let id = self.store.id_of(&name(mailbox)).await.unwrap();
        id.unwrap_or_else(|| panic!("nobody has the name {mailbox}"))
    }

    /// Those with a name of their folder: that, and how long ago each session came first.
    async fn origins(&self) -> Vec<(String, String, Option<Duration>)> {
        let now = *self.time.lock().unwrap();
        let passed = |at| now.duration_since(SystemTime::UNIX_EPOCH + Duration::from_millis(at));
        let all = self.store.origins().await.unwrap().into_iter();
        let all = all.map(|(name, its)| {
            let came = its.came_at.map(|at| passed(at).unwrap());
            (name.to_string(), its.folder, came)
        });
        all.collect()
    }

    async fn take_over(&mut self, from: &str, to: &str) -> Renamed {
        let taken = self.store.take_over(&name(from), &name(to)).await;
        taken.unwrap()
    }

    /// The name of the open mailbox whose session had this conversation.
    async fn of_conversation(&self, folder: &Path, conversation: &str) -> String {
        let its = self.store.mailbox_of(folder, conversation).await.unwrap();
        for (name, _) in self.store.mailboxes().await.unwrap() {
            if self.store.leads_to(&name).await.unwrap() == its {
                return name.to_string();
            }
        }
        panic!("{its:?} is not open");
    }

    /// Its session has ended. Whether its mailbox closes with it.
    async fn ends(&mut self, mailbox: &str) -> bool {
        self.leave(mailbox).await;
        self.closes(mailbox).await
    }

    async fn closes(&mut self, mailbox: &str) -> bool {
        self.store.close_empty(&[name(mailbox)]).await.unwrap() > 0
    }

    async fn names(&self) -> Vec<String> {
        let all = self.store.mailboxes().await.unwrap().into_iter();
        all.map(|(name, _)| name.to_string()).collect()
    }

    async fn handed(&mut self, to: &str) -> (Received, MessageId) {
        let message = message(to);
        let received = self.store.handed(&message, DAY * 30, &LIMITS);
        (received.await.unwrap(), message.message().id)
    }

    async fn waiting(&mut self, mailbox: &str) -> Vec<MessageId> {
        let waiting = self
            .store
            .mailbox(&name(mailbox), Part::ALL)
            .await
            .unwrap()
            .messages;
        waiting.iter().map(|waiting| waiting.message.id).collect()
    }
}

/// A session that may say all but its conversation.
async fn enters(
    store: &mut Store,
    folder: &Path,
    before: Option<&SessionName>,
    held: &[SessionName],
    process: Option<&str>,
    agent: Option<&AgentName>,
) -> Result<SessionName, StoreError> {
    let comer = Comer {
        before,
        held,
        process,
        agent,
        ..Comer::default()
    };
    store.enter_as(folder, &comer).await
}

async fn open(path: &Path, time: &Arc<Mutex<SystemTime>>) -> Store {
    let time = Arc::clone(time);
    Store::open(path, &StoreKey::from_bytes(&[7; 32]))
        .await
        .unwrap()
        .with_clock(move || *time.lock().unwrap())
}

fn name(name: &str) -> SessionName {
    name.parse().unwrap()
}

/// Machine 1 is this one.
fn key(machine: u8) -> SigningKey {
    SigningKey::from_bytes(&[machine; 32])
}

fn other() -> MachineKey {
    key(2).machine_key()
}

fn message(to: &str) -> Verified {
    message_from("api", to)
}

/// To a session on machine 2.
fn question(from: &str) -> Verified {
    key(1).sign(Draft {
        to_machine: other(),
        ..draft(from, "api", None)
    })
}

fn message_from(from: &str, to: &str) -> Verified {
    key(2).sign(draft(from, to, None))
}

/// For machine 1.
fn draft(from: &str, to: &str, in_reply_to: Option<MessageId>) -> Draft {
    Draft {
        id: MessageId::random(),
        from: name(from),
        from_id: None,
        to: name(to),
        to_machine: key(1).machine_key(),
        in_reply_to,
        depth: 0,
        broadcast: None,
        no_hurry: false,
        sent_at_ms: 0,
        content_type: None,
        text: Text::from("hello"),
    }
}

#[tokio::test]
async fn d15_a_name_never_seen_is_refused_at_once() {
    let mut node = Node::new().await;
    assert_eq!(node.handed("web").await.0, UNKNOWN);
    node.enter("/src/web").await;
    assert_eq!(node.handed("web").await.0, Received::Accepted);
    assert_eq!(node.handed("web-2").await.0, UNKNOWN);
}

#[tokio::test]
async fn d15_a_known_name_without_a_session_holds_its_messages() {
    let mut node = Node::new().await;
    node.enter("/src/web").await;
    node.leave("web").await;
    node = node.reopen().await;
    let (received, id) = node.handed("web").await;
    assert_eq!(received, Received::Accepted);
    assert_eq!(node.enter("/src/web").await, "web");
    assert_eq!(node.waiting("web").await, [id]);
}

#[tokio::test]
async fn the_default_name_is_the_folder_and_then_a_number() {
    let mut node = Node::new().await;
    for expected in ["web", "web-2", "web-3"] {
        assert_eq!(node.enter("/src/web").await, expected);
    }
    assert_eq!(node.enter("/other/web").await, "web-4", "another folder");
}

#[tokio::test]
async fn a_folder_name_with_other_characters_is_converted() {
    let mut node = Node::new().await;
    let long = format!("/src/{}", "x".repeat(100));
    for (folder, expected) in [
        ("/src/Web App", "web-app".to_owned()),
        ("/src/.config", "config".to_owned()),
        ("/src/my_app-1.2", "my_app-1.2".to_owned()),
        ("/src/\u{e9}t\u{e9}", "t".to_owned()),
        ("/src/\u{65e5}\u{672c}", "session".to_owned()),
        ("/src/User", "user-session".to_owned()),
        ("/src/System.", "system.-session".to_owned()),
        ("/home/user", "user-session-2".to_owned()),
        ("/", "session-2".to_owned()),
        (long.as_str(), "x".repeat(64)),
        (long.as_str(), format!("{}-2", "x".repeat(62))),
    ] {
        assert_eq!(node.enter(folder).await, expected, "{folder}");
    }
}

#[tokio::test]
async fn a_mailbox_has_one_live_session_at_most() {
    let mut node = Node::new().await;
    assert_eq!(node.enter("/src/web").await, "web");
    assert_eq!(node.enter("/src/web").await, "web-2");
    node.leave("web").await;
    assert_eq!(node.enter("/src/web").await, "web");
    assert_eq!(node.enter("/src/web").await, "web-3");
}

#[tokio::test]
async fn a_returning_session_takes_back_its_folders_free_mailbox() {
    let mut node = Node::new().await;
    node.enter("/src/web").await;
    node.enter("/src/web").await;
    node.enter("/src/db").await;
    node = node.reopen().await;
    assert_eq!(node.enter("/src/web").await, "web");
    assert_eq!(node.enter("/other/web").await, "web-3", "not its folder");
    assert_eq!(node.enter("/src/web").await, "web-2");

    node.leave("web-2").await;
    assert_eq!(node.enter("/src/web").await, "web-2");
}

/// Somebody chose that name for what its session does, and writes to it for that.
#[tokio::test]
async fn a_mailbox_with_a_chosen_name_waits_for_its_own_session() {
    let mut node = Node::new().await;
    let long = format!("/src/{}", "x".repeat(100));
    for (folder, own) in [("/src/web", "web"), (long.as_str(), &"x".repeat(64))] {
        for chosen in [
            "front", "web-", "web-0", "web-1", "web-02", "web-2b", "webs-2", "x-2",
        ] {
            assert_eq!(node.resume(folder, "its").await, own);
            assert_eq!(node.rename(own, chosen).await, Renamed::Done);
            node.leave(chosen).await;
            let other = node.resume(folder, "new").await;
            assert_ne!(other, chosen, "a new session");
            node.leave(&other).await;
            assert_eq!(node.come_back(folder, chosen).await, chosen, "by its name");
            node.leave(chosen).await;
            assert_eq!(
                node.resume(folder, "its").await,
                chosen,
                "by its conversation"
            );
            // The next round starts with its default name.
            node.leave(chosen).await;
            node = Node::new().await;
        }
    }
}

#[tokio::test]
async fn d16_renaming_takes_the_messages_along() {
    let mut node = Node::new().await;
    node.enter("/src/web").await;
    let (_, unread) = node.handed("web").await;
    let (_, ended) = node.handed("web").await;
    let ack = |by| (name(by), other());
    let (by, from) = ack("web");
    node.store.ack(&by, &from, ended).await.unwrap();

    assert_eq!(node.rename("web", "front").await, Renamed::Done);
    node = node.reopen().await;
    assert_eq!(node.waiting("front").await, [unread]);
    assert_eq!(node.waiting("web").await, []);
    let (by, from) = ack("front");
    let acked = node.store.ack(&by, &from, ended).await.unwrap();
    assert_eq!(acked, Acked::Before);
}

#[tokio::test]
async fn d16_the_old_name_forwards_for_7_days() {
    let mut node = Node::new().await;
    node.enter("/src/web").await;
    assert_eq!(node.rename("web", "front").await, Renamed::Done);
    node.wait(DAY * 7 - MOMENT).await;
    node = node.reopen().await;
    let (received, id) = node.handed("web").await;
    assert_eq!(received, Received::Accepted);
    assert_eq!(node.waiting("front").await, [id]);
    node.wait(MOMENT).await;
    assert_eq!(node.handed("web").await.0, UNKNOWN);
    assert_eq!(node.handed("front").await.0, Received::Accepted);
}

/// The time counts, not when the node last looked.
#[tokio::test]
async fn d16_forwarding_ends_on_time_without_a_sweep() {
    let mut node = Node::new().await;
    node.enter("/src/web").await;
    assert_eq!(node.rename("web", "front").await, Renamed::Done);
    *node.time.lock().unwrap() += DAY * 7;
    assert_eq!(node.handed("web").await.0, UNKNOWN);
    assert_eq!(node.enter("/other/web").await, "web");
}

#[tokio::test]
async fn d16_a_mailbox_renamed_twice_gets_the_mail_of_both_old_names() {
    let mut node = Node::new().await;
    node.enter("/src/a").await;
    assert_eq!(node.rename("a", "b").await, Renamed::Done);
    node.wait(DAY * 4).await;
    assert_eq!(node.rename("b", "c").await, Renamed::Done);
    let (_, one) = node.handed("a").await;
    let (_, two) = node.handed("b").await;
    assert_eq!(node.waiting("c").await, [one, two]);
    node.wait(DAY * 3).await;
    assert_eq!(node.handed("a").await.0, UNKNOWN, "its own 7 days");
}

#[tokio::test]
async fn a_mailbox_can_take_its_old_name_back() {
    let mut node = Node::new().await;
    node.enter("/src/a").await;
    assert_eq!(node.rename("a", "b").await, Renamed::Done);
    assert_eq!(node.rename("b", "a").await, Renamed::Done);
    let (_, one) = node.handed("a").await;
    let (_, two) = node.handed("b").await;
    assert_eq!(node.waiting("a").await, [one, two]);
}

/// New mail goes to whoever has the name now. An answer goes to the one that asked, whatever that is called.
#[tokio::test]
async fn d23_a_name_that_was_given_up_is_free_at_once_for_whoever_asks_for_it() {
    let mut node = Node::new().await;
    node.enter("/src/a").await;
    node.enter("/src/b").await;
    assert_eq!(node.rename("a", "c").await, Renamed::Done);
    assert_eq!(node.rename("b", "c").await, Renamed::Taken, "it is used");
    let (_, before) = node.handed("a").await;
    assert_eq!(node.rename("b", "a").await, Renamed::Done);
    let (_, after) = node.handed("a").await;
    assert_eq!(node.waiting("c").await, [before]);
    assert_eq!(node.waiting("a").await, [after]);
    assert_eq!(node.rename("never-seen", "d").await, Renamed::Unknown);
    assert_eq!(node.rename("a", "a").await, Renamed::Done);
    assert_eq!(node.handed("a").await.0, Received::Accepted);
}

/// Otherwise the next session of a folder would get the mail of one that has just been named after its title.
#[tokio::test]
async fn d23_bark_itself_gives_nobody_a_name_that_leads_to_another_mailbox() {
    let mut node = Node::new().await;
    node.enter("/src/a").await;
    assert_eq!(node.rename("a", "c").await, Renamed::Done);
    assert_eq!(node.enter("/other/a").await, "a-2");
    node.enter("/src/b").await;
    assert_eq!(node.entitle("b", "A").await.as_deref(), Some("a-3"));
    let (_, mail) = node.handed("a").await;
    assert_eq!(node.waiting("c").await, [mail]);
}

#[tokio::test]
async fn a_renamed_mailbox_is_still_live() {
    let mut node = Node::new().await;
    node.enter("/src/a").await;
    assert_eq!(node.rename("a", "b").await, Renamed::Done);
    assert_eq!(node.enter("/src/a").await, "a-2");
}

/// Otherwise the notices about what it sent would be lost with the old name.
#[tokio::test]
async fn d16_renaming_takes_the_notices_along() {
    let mut node = Node::new().await;
    node.enter("/src/api").await;
    let sent = message("web");
    node.store.queue(from_ref(&sent), DAY).await.unwrap();
    assert_eq!(node.rename("api", "back").await, Renamed::Done);
    node.wait(DAY).await;
    assert_eq!(node.notices("back").await, 1);
    assert_eq!(node.notices("api").await, 0);
}

#[tokio::test]
async fn d17_an_abandoned_mailbox_ends_its_messages_and_goes_away() {
    let mut node = Node::new().await;
    node.enter("/src/web").await;
    assert_eq!(node.rename("web", "front").await, Renamed::Done);
    node.leave("front").await;
    node.wait(DAY).await;
    let (_, id) = node.handed("front").await;
    node.wait(DAY * 29 - MOMENT).await;
    assert_eq!(node.waiting("front").await, [id]);
    assert_eq!(node.store.receipts(&other(), 10).await.unwrap(), []);
    node.wait(MOMENT).await;
    let receipt = Receipt {
        id,
        end: End::Expired,
    };
    assert_eq!(node.store.receipts(&other(), 10).await.unwrap(), [receipt]);
    for gone in ["front", "web"] {
        assert_eq!(node.handed(gone).await.0, UNKNOWN);
    }
    assert_eq!(node.enter("/src/web").await, "web", "as if new");
}

#[tokio::test]
async fn d17_a_mailbox_in_use_is_never_abandoned() {
    let mut node = Node::new().await;
    node.enter("/src/web").await;
    for _ in 0..3 {
        node.wait(DAY * 20).await;
    }
    // The node stops without a word from the session.
    node = node.reopen().await;
    node.wait(DAY * 30 - MOMENT).await;
    assert_eq!(node.handed("web").await.0, Received::Accepted);
    node.wait(MOMENT).await;
    assert_eq!(node.handed("web").await.0, UNKNOWN);
}

/// That a session is there is noted once an hour, so after the end of a node it may be known an hour less exactly.
#[tokio::test]
async fn d17_a_mailbox_counts_from_at_most_an_hour_before_the_node_ended() {
    let mut node = Node::new().await;
    node.enter("/src/web").await;
    for _ in 0..3 {
        node.wait(HOUR).await;
    }
    node.wait(HOUR - MOMENT).await;
    node = node.reopen().await;
    node.wait(DAY * 30 - HOUR).await;
    assert_eq!(node.handed("web").await.0, Received::Accepted);
    node.wait(MOMENT).await;
    assert_eq!(node.handed("web").await.0, UNKNOWN);
}

/// What was accepted once is never refused later (D2).
#[tokio::test]
async fn a_repeat_is_accepted_also_when_its_mailbox_is_gone() {
    let mut node = Node::new().await;
    node.enter("/src/web").await;
    let message = message("web");
    let mut answers = Vec::new();
    for _ in 0..2 {
        let received = node.store.handed(&message, DAY * 30, &LIMITS);
        answers.push(received.await.unwrap());
        node.leave("web").await;
        node.wait(DAY * 30).await;
    }
    assert_eq!(answers, [Received::Accepted, Received::Accepted]);
}

/// Both are still running, and come back in any order.
#[tokio::test]
async fn sessions_of_one_folder_keep_their_mailboxes_when_the_node_restarts() {
    let mut node = Node::new().await;
    node.enter("/src/web").await;
    node.enter("/src/web").await;
    assert_eq!(node.rename("web-2", "front").await, Renamed::Done);
    node = node.reopen().await;
    assert_eq!(node.come_back("/src/web", "front").await, "front");
    assert_eq!(node.come_back("/src/web", "web").await, "web");
}

#[tokio::test]
async fn a_session_gets_only_a_free_mailbox_of_its_own_folder_back() {
    let mut node = Node::new().await;
    node.enter("/src/web").await;
    node.enter("/src/db").await;
    node.leave("db").await;
    assert_eq!(node.come_back("/src/web", "web").await, "web-2", "in use");
    assert_eq!(
        node.come_back("/src/web", "db").await,
        "web-3",
        "not its own"
    );
    assert_eq!(node.come_back("/src/api", "gone").await, "api");
}

#[tokio::test]
async fn a_new_session_never_gets_the_notices_of_an_old_one() {
    let mut node = Node::new().await;
    node.enter("/src/api").await;
    let (expired, delivered) = (message("web"), message("web"));
    for message in [&expired, &delivered] {
        node.store.queue(from_ref(message), DAY * 30).await.unwrap();
    }
    let late = delivered.message().id;
    let there = delivered.message().to_machine;
    node.store.accepted(&there, late).await.unwrap();
    node.leave("api").await;
    node.wait(DAY * 30).await;
    assert_eq!(node.enter("/other/api").await, "api");
    let receipt = Receipt {
        id: late,
        end: End::Expired,
    };
    node.store.ended(&there, receipt).await.unwrap();
    assert_eq!(node.notices("api").await, 0);
}

#[tokio::test]
async fn d17_a_mailbox_that_was_just_taken_again_is_not_abandoned() {
    let mut node = Node::new().await;
    node.enter("/src/web").await;
    node.leave("web").await;
    node.wait(DAY * 29).await;
    node.enter("/src/web").await;
    // The node dies before its next sweep.
    node = node.reopen().await;
    node.wait(DAY).await;
    assert_eq!(node.handed("web").await.0, Received::Accepted);
}

#[tokio::test]
async fn renaming_a_mailbox_without_a_session_does_not_make_it_live() {
    let mut node = Node::new().await;
    node.enter("/src/web").await;
    node.leave("web").await;
    assert_eq!(node.rename("web", "front").await, Renamed::Done);
    assert_eq!(node.come_back("/src/web", "front").await, "front");
}

#[tokio::test]
async fn a_clock_that_was_ahead_keeps_no_name_for_longer() {
    let mut node = Node::new().await;
    *node.time.lock().unwrap() += DAY * 365;
    node.enter("/src/web").await;
    assert_eq!(node.rename("web", "front").await, Renamed::Done);
    node.leave("front").await;
    *node.time.lock().unwrap() -= DAY * 365;
    node.wait(Duration::ZERO).await;
    node.wait(DAY * 7).await;
    assert_eq!(node.handed("web").await.0, UNKNOWN);
    node.wait(DAY * 23).await;
    assert_eq!(node.handed("front").await.0, UNKNOWN);
}

#[tokio::test]
async fn all_mailboxes_are_listed_with_whether_they_have_a_session() {
    let mut node = Node::new().await;
    assert_eq!(node.store.mailboxes().await.unwrap(), []);
    for folder in ["/src/web", "/src/api", "/src/web"] {
        node.enter(folder).await;
    }
    node.leave("web").await;
    assert_eq!(node.rename("web-2", "front").await, Renamed::Done);
    let listed = [("api", true), ("front", true), ("web", false)];
    let listed = listed.map(|(mailbox, live)| (name(mailbox), live));
    assert_eq!(node.store.mailboxes().await.unwrap(), listed);
}

/// The node may stop after it renamed the mailbox and before the session hears it.
#[tokio::test]
async fn a_returning_session_finds_its_mailbox_by_the_name_it_had() {
    let mut node = Node::new().await;
    for expected in ["web", "web-2"] {
        assert_eq!(node.enter("/src/web").await, expected);
    }
    assert_eq!(node.rename("web-2", "front").await, Renamed::Done);
    for mailbox in ["web", "front"] {
        node.leave(mailbox).await;
    }
    let before = name("web-2");
    let found = node.store.enter(Path::new("/src/web"), Some(&before));
    assert_eq!(found.await.unwrap(), name("front"));
}

#[tokio::test]
async fn a_name_leads_to_a_mailbox_also_after_it_was_renamed() {
    let mut node = Node::new().await;
    node.enter("/src/web").await;
    node.enter("/src/api").await;
    assert_eq!(node.rename("web", "front").await, Renamed::Done);
    let leads = async |to| node.store.leads_to(&name(to)).await.unwrap();
    assert!(leads("web").await.is_some());
    assert_eq!(leads("web").await, leads("front").await);
    assert_ne!(leads("web").await, leads("api").await);
    assert_eq!(leads("nobody").await, None);
}

/// What the message says of its mailbox is the id, and that one has another name now.
#[tokio::test]
async fn d23_a_name_is_free_also_while_a_message_from_it_waits() {
    let mut node = Node::new().await;
    for folder in ["/src/api", "/src/web"] {
        node.enter(folder).await;
    }
    let asked = question("api");
    let asks = asked.message().id;
    node.store.queue(&[asked], DAY * 30).await.unwrap();
    assert_eq!(node.rename("api", "ops").await, Renamed::Done);
    assert_eq!(node.rename("web", "api").await, Renamed::Done);
    let answer = key(2).sign(draft("api", "api", Some(asks)));
    let received = node.store.handed(&answer, DAY, &LIMITS).await;
    assert_eq!(received.unwrap(), Received::Accepted);
    assert_eq!(node.waiting("ops").await, [answer.message().id]);
    assert_eq!(node.waiting("api").await, []);
    node.wait(DAY * 8).await;
    assert_eq!(node.enter("/other/ops").await, "ops-2");
}

#[tokio::test]
async fn a_resumed_conversation_gets_its_own_mailbox_back() {
    let mut node = Node::new().await;
    assert_eq!(node.resume("/src/web", "one").await, "web");
    assert_eq!(node.resume("/src/web", "two").await, "web-2");
    assert_eq!(node.resume("/src/web", "three").await, "web-3");
    assert_eq!(node.rename("web-3", "front").await, Renamed::Done);
    node = node.reopen().await;
    assert_eq!(node.resume("/src/web", "three").await, "front");
    assert_eq!(node.resume("/src/web", "two").await, "web-2");
    assert_eq!(node.resume("/src/web", "one").await, "web");
}

/// Those are of sessions that may come back, also when nothing waits there.
#[tokio::test]
async fn an_unknown_conversation_gets_a_new_mailbox() {
    let mut node = Node::new().await;
    node.resume("/src/web", "one").await;
    let (_, waits) = node.handed("web").await;
    node.resume("/src/web", "two").await;
    node = node.reopen().await;
    assert_eq!(node.resume("/src/web", "new").await, "web-3");
    assert!(node.waiting("web-3").await.is_empty());
    assert_eq!(node.enter("/src/web").await, "web-4", "it names none");
    assert_eq!(node.resume("/src/web", "one").await, "web");
    assert_eq!(node.waiting("web").await, [waits]);
    assert_eq!(node.resume("/src/web", "two").await, "web-2");
}

/// Written in the step that gives it the mailbox: the node may die right after that.
#[tokio::test]
async fn a_conversation_has_its_mailbox_from_the_moment_that_it_enters() {
    let mut node = Node::new().await;
    let folder = Path::new("/src/web");
    for (conversation, own) in [("one", "web"), ("two", "web-2")] {
        node.resume("/src/web", conversation).await;
        node = node.reopen().await;
        assert_eq!(node.of_conversation(folder, conversation).await, own);
    }
    let elsewhere = node.store.mailbox_of(Path::new("/src/api"), "one").await;
    assert_eq!(elsewhere.unwrap(), None);
}

#[tokio::test]
async fn a_mailbox_in_use_is_not_given_away_and_stays_that_of_its_conversation() {
    let mut node = Node::new().await;
    assert_eq!(node.resume("/src/web", "one").await, "web");
    let second = node.comes("/src/web", Some("one"), Some("2"), &[]).await;
    assert_eq!(second, "web-2", "a second one");
    node.leave("web").await;
    node.leave("web-2").await;
    assert_eq!(node.resume("/src/web", "other").await, "web-3");
    // The second one comes back, and the first is still to come.
    node = node.reopen().await;
    for (process, held, own) in [
        ("3", &["web", "web-2"], "web-4"),
        ("2", &["web", "web"], "web-2"),
        ("1", &["web-2", "web-2"], "web"),
    ] {
        let comes = node.comes("/src/web", Some("one"), Some(process), held);
        assert_eq!(comes.await, own, "{process}");
    }
}

/// Nobody can tell two of them apart, so mail for whoever works there finds the next one. But only one of the
/// same program, and never a session that can be recognised.
#[tokio::test]
async fn a_session_that_names_no_conversation_follows_one_of_the_same_program() {
    let mut node = Node::new().await;
    let folder = Path::new("/src/web");
    let (codex, agy) = (agent("codex"), agent("agy"));
    for (process, agent, own) in [
        ("1", None, "web"),
        ("2", Some(&codex), "web-2"),
        ("3", Some(&codex), "web-2"),
        ("4", None, "web"),
        ("5", Some(&agy), "web-3"),
    ] {
        let entered = enters(&mut node.store, folder, None, &[], Some(process), agent).await;
        assert_eq!(entered.unwrap(), name(own), "{process}");
        node.leave(own).await;
    }
    let one = node.comes("/src/web", Some("one"), Some("6"), &[]).await;
    assert_eq!(one, "web-4");
    node.leave("web-4").await;
    assert_eq!(node.comes("/src/web", None, Some("7"), &[]).await, "web");
    let next = node.comes("/src/web", None, Some("8"), &[]).await;
    assert_eq!(next, "web-5", "that of a session is not free");
}

/// Its program starts another MCP server when somebody begins anew there, and may name no conversation. The
/// mailbox of a session that was closed before is older, and has a name that this one could have.
#[tokio::test]
async fn a_window_keeps_its_mailbox_also_with_a_chosen_name() {
    for new in [[None, None], [Some("one"), Some("two")]] {
        let mut node = Node::new().await;
        for (window, own) in [("1", "web"), ("2", "web-2"), ("3", "web-3")] {
            let comes = node.comes("/src/web", None, Some(window), &[]).await;
            assert_eq!(comes, own);
        }
        assert_eq!(node.rename("web-3", "front").await, Renamed::Done);
        for own in ["web", "web-2", "front"] {
            node.leave(own).await;
        }
        for ((window, own), new) in [("2", "web-2"), ("3", "front")].into_iter().zip(new) {
            let comes = node.comes("/src/web", new, Some(window), &[]).await;
            assert_eq!(comes, own, "{window}, {new:?}");
            node.leave(own).await;
        }
        let elsewhere = node.comes("/src/api", new[0], Some("3"), &[]).await;
        assert_eq!(elsewhere, "api");
    }
}

/// The mailbox is that of the new conversation too, as after a `/clear`. One that has a mailbox already goes there.
#[tokio::test]
async fn the_conversation_counts_more_than_the_window() {
    let mut node = Node::new().await;
    assert_eq!(node.resume("/src/web", "other").await, "web");
    for conversation in ["one", "two"] {
        let comes = node.comes("/src/web", Some(conversation), Some("1"), &[]);
        assert_eq!(comes.await, "web-2");
        node.leave("web-2").await;
    }
    node.leave("web").await;
    let other = node.comes("/src/web", Some("other"), Some("1"), &[]).await;
    assert_eq!(other, "web");
    node = node.reopen().await;
    for conversation in ["one", "two"] {
        assert_eq!(node.resume("/src/web", conversation).await, "web-2");
        node.leave("web-2").await;
    }
}

/// Two agents of one window were closed. The conversation says which one comes back, or else it is the last.
#[tokio::test]
async fn of_several_mailboxes_of_a_window_the_last_one_counts() {
    let mut node = Node::new().await;
    for (conversation, own) in [
        (Some("one"), "web"),
        (Some("one"), "web-2"),
        (None, "web-3"),
    ] {
        let comes = node.comes("/src/web", conversation, Some("1"), &[]);
        assert_eq!(comes.await, own);
    }
    for own in ["web-3", "web-2", "web"] {
        node.wait(MOMENT).await;
        node.leave(own).await;
    }
    let last = node.comes("/src/web", Some("new"), Some("1"), &[]).await;
    assert_eq!(last, "web");
    // `web` is that of the conversation, but in use, and `web-2` had it too.
    node.leave("web").await;
    let comes = node.comes("/src/web", Some("one"), Some("1"), &["web"]);
    assert_eq!(comes.await, "web-2");
    let none = node.comes("/src/web", None, Some("1"), &["web"]).await;
    assert_eq!(none, "web-3");
    let new = node.comes("/src/web", None, Some("1"), &["web"]).await;
    assert_eq!(new, "web-4", "all are in use");
}

/// Its mailbox is that of another program. Before the handshake nobody knows which one it is.
#[tokio::test]
async fn a_window_with_another_agent_program_does_not_get_the_mailbox() {
    let mut node = Node::new().await;
    let folder = Path::new("/src/web");
    let (web, claude, agy) = (name("web"), agent("claude"), agent("agy"));
    for (says, own) in [
        (Some(&claude), "web"),
        (Some(&agy), "web-2"),
        (Some(&claude), "web"),
        (None, "web"),
        (Some(&agy), "web"),
    ] {
        let comer = Comer {
            own: std::slice::from_ref(&web),
            process: Some("1"),
            agent: says,
            ..Comer::default()
        };
        let entered = node.store.enter_as(folder, &comer).await;
        assert_eq!(entered.unwrap(), name(own), "{says:?}");
        node.leave(own).await;
    }
}

/// It says a name that leads nowhere, as after a renaming that nobody told it. Its window knows better than a
/// conversation from before a `/clear`. But if that had several, one could be that of another agent.
#[tokio::test]
async fn a_session_that_lost_its_mailbox_gets_the_only_one_of_its_window() {
    let mut node = Node::new().await;
    for conversation in ["one", "two", "three"] {
        node.resume("/src/web", conversation).await;
    }
    node = node.reopen().await;
    let (both, folder) = ([name("web-2"), name("web-3")], Path::new("/src/web"));
    for (own, expected) in [(&both[..1], "web-2"), (&both, "web"), (&[], "web")] {
        let comer = Comer {
            conversation: Some("one"),
            own,
            is_lost: true,
            ..Comer::default()
        };
        let entered = node.store.enter_as(folder, &comer).await;
        assert_eq!(entered.unwrap(), name(expected), "{own:?}");
        node.leave(expected).await;
    }
}

/// Its server was started for one conversation. So what a hook of its window has said counts for nothing, and of several
/// mailboxes that its window had, any could be that of another session there. One alone it keeps for a new conversation.
#[tokio::test]
async fn a_session_that_is_certain_gets_the_mailbox_of_its_conversation() {
    let (one, both) = (["web-2"].as_slice(), ["web-2", "web-3"].as_slice());
    for (conversation, own, if_certain, otherwise) in [
        ("one", one, "web", "web-2"),
        ("one", both, "web", "web-3"),
        ("two", both, "web-2", "web-2"),
        ("three", both, "web-3", "web-3"),
        ("new", one, "web-2", "web-2"),
        ("new", both, "web-4", "web-3"),
    ] {
        for (is_certain, expected) in [(true, if_certain), (false, otherwise)] {
            let mut node = Node::new().await;
            for conversation in ["one", "two", "three"] {
                node.resume("/src/web", conversation).await;
                node.wait(Duration::from_secs(1)).await;
            }
            assert_eq!(node.goes_on("web-2", "two", &[]).await, None);
            assert_eq!(node.goes_on("web-3", "three", &[]).await, None);
            node = node.reopen().await;
            let own: Vec<_> = own.iter().copied().map(name).collect();
            let comer = Comer {
                conversation: Some(conversation),
                is_certain,
                own: &own,
                ..Comer::default()
            };
            let entered = node.store.enter_as(Path::new("/src/web"), &comer).await;
            let case = format!("{conversation}, {own:?}, {is_certain}");
            assert_eq!(entered.unwrap(), name(expected), "{case}");
            let all = node.store.unended(&other()).await.unwrap().mailboxes;
            let has = all.iter().find(|it| it.name == name(expected)).unwrap();
            // Otherwise the hook may have known better.
            if is_certain {
                assert_eq!(has.conversation.as_deref(), Some(conversation), "{case}");
            }
        }
    }
}

/// An older node may have given each of two sessions the mailbox of the other one. No hook can cure that, as each
/// mailbox is in use then. After a start of the node both are free.
#[tokio::test]
async fn sessions_that_are_certain_do_not_come_back_swapped() {
    let swapped = [("one", "web-2", "web"), ("two", "web", "web-2")];
    let turned = [swapped[1], swapped[0]];
    for (is_certain, order) in [(true, swapped), (true, turned), (false, swapped)] {
        let mut node = Node::new().await;
        for conversation in ["one", "two"] {
            node.resume("/src/web", conversation).await;
        }
        node = node.reopen().await;
        for (conversation, before, its) in order {
            let before = name(before);
            let comer = Comer {
                conversation: Some(conversation),
                before: Some(&before),
                is_certain,
                ..Comer::default()
            };
            let entered = node.store.enter_as(Path::new("/src/web"), &comer).await;
            let expected = if is_certain {
                name(its)
            } else {
                before.clone()
            };
            let case = format!("{conversation}, {is_certain}, {order:?}");
            assert_eq!(entered.unwrap(), expected, "{case}");
            if is_certain {
                let all = node.store.unended(&other()).await.unwrap().mailboxes;
                let has = all.iter().find(|it| it.name == expected).unwrap();
                assert_eq!(has.conversation.as_deref(), Some(conversation), "{case}");
            }
        }
    }
}

/// Another window may have the same conversation, and with it the mailbox. The one that it is in then goes on saying whose it was:
/// by that a hook sees later that it has to bring the session home.
#[tokio::test]
async fn a_session_that_is_certain_comes_back_to_its_own_mailbox_while_that_of_its_conversation_is_in_use()
 {
    let mut node = Node::new().await;
    node.resume("/src/web", "one").await;
    node.resume("/src/web", "two").await;
    node.leave("web-2").await;
    let before = name("web-2");
    let comer = Comer {
        conversation: Some("one"),
        before: Some(&before),
        is_certain: true,
        ..Comer::default()
    };
    let entered = node.store.enter_as(Path::new("/src/web"), &comer).await;
    assert_eq!(entered.unwrap(), before);
    let all = node.store.unended(&other()).await.unwrap().mailboxes;
    let has = all.iter().find(|it| it.name == before).unwrap();
    assert_eq!(has.conversation.as_deref(), Some("two"));
}

/// It says what it was started with. After a `/clear` its window has told a newer conversation, which its mailbox
/// keeps, but only a hook is believed more than what a server says when it starts. One that is not in its mailbox yet
/// says the newest that anybody knows.
#[tokio::test]
async fn a_session_that_is_back_does_not_bring_back_an_older_conversation() {
    let folder = Path::new("/src/web");
    for (by_hook, is_known, is_lost, own, expected) in [
        (true, true, false, "web", "newer"),
        (true, false, true, "web", "newer"),
        (true, false, true, "nobody", "older"),
        (true, false, false, "web", "newer"),
        (false, true, false, "web", "newer"),
        (false, false, true, "web", "newer"),
        (false, false, false, "web", "older"),
    ] {
        let mut node = Node::new().await;
        let window = Some("window");
        let entered = node.comes("/src/web", Some("older"), window, &[]).await;
        assert_eq!(entered, "web");
        if by_hook {
            assert_eq!(node.goes_on("web", "newer", &[]).await, None);
        } else {
            node.leave("web").await;
            let entered = node.comes("/src/web", Some("newer"), window, &[]).await;
            assert_eq!(entered, "web");
        }
        node = node.reopen().await;
        let (web, own) = (name("web"), [name(own)]);
        let comer = Comer {
            conversation: Some("older"),
            before: is_known.then_some(&web),
            is_lost,
            own: &own,
            ..Comer::default()
        };
        let entered = node.store.enter_as(folder, &comer).await.unwrap();
        assert_eq!(entered, web);
        let all = node.store.unended(&other()).await.unwrap().mailboxes;
        let has = all[0].conversation.as_deref();
        let case = (by_hook, is_known, is_lost, &own);
        assert_eq!(has, Some(expected), "{case:?}");
    }
}

/// Nobody of the window comes back for what it left, so another window may have it. But one that its window did not
/// leave waits: a server of that window may only start again.
#[tokio::test]
async fn a_window_lets_go_of_its_mailboxes_only_when_it_goes_on_in_another_one() {
    let folder = Path::new("/src/web");
    for (conversation, by_hook, is_lost, before, leaves) in [
        ("older", false, false, None, true),
        // The hook of the window has named another one since the server was started with this.
        ("older", true, false, None, false),
        ("first", false, false, None, false),
        ("new", false, false, None, false),
        ("older", false, true, None, false),
        ("older", false, false, Some("web-3"), false),
        // An older bark did not say of this one whose it was.
        ("older", false, false, Some("web"), false),
    ] {
        let mut node = Node::new().await;
        assert_eq!(node.resume("/src/web", "older").await, "web");
        for (own, expected) in [("first", "web-2"), ("second", "web-3")] {
            let held = [name("web-2")];
            let comer = Comer {
                conversation: Some(own),
                held: &held,
                process: Some("window"),
                ..Comer::default()
            };
            let entered = node.store.enter_as(folder, &comer).await;
            assert_eq!(entered.unwrap(), name(expected));
        }
        if by_hook {
            assert_eq!(node.goes_on("web-3", "second", &[]).await, None);
        }
        node = node.reopen().await;
        let (own, before) = ([name("web-2"), name("web-3")], before.map(name));
        let comer = Comer {
            conversation: Some(conversation),
            own: &own,
            is_lost,
            before: before.as_ref(),
            process: Some("server 2"),
            ended: Some("ended"),
            ..Comer::default()
        };
        let entered = node.store.enter_as(folder, &comer).await.unwrap();
        let has = node.store.processes().await.unwrap();
        let left = own.iter().filter(|own| **own != entered);
        let left: Vec<_> = left
            .map(|own| has.iter().find(|(name, _)| name == own).unwrap())
            .map(|(_, process)| process.as_str())
            .collect();
        let expected = if leaves { "ended" } else { "window" };
        let case = (conversation, by_hook, is_lost, &before);
        assert!(left.iter().all(|its| *its == expected), "{case:?}: {has:?}");
        let expected = leaves || is_lost || before == Some(name("web"));
        assert_eq!(entered == name("web"), expected, "{case:?}");
    }
}

/// Otherwise nobody could tell which one it leads to.
#[tokio::test]
async fn a_conversation_has_one_mailbox_in_each_folder() {
    let mut node = Node::new().await;
    assert_eq!(node.resume("/src/web", "one").await, "web");
    assert_eq!(node.resume("/src/web", "window").await, "web-2");
    let left = name("web-2");
    let comes = node.store.comes("one", Some("background"), Some(&left));
    comes.await.unwrap();
    assert_eq!(
        node.of_conversation(Path::new("/src/web"), "one").await,
        "web"
    );
}

/// The next session of that conversation may take it over then, also from one that runs on.
#[tokio::test]
async fn a_mailbox_is_with_the_newest_conversation_of_its_session() {
    let mut node = Node::new().await;
    let [web, api] = ["/src/web", "/src/api"].map(Path::new);
    assert_eq!(node.resume("/src/web", "one").await, "web");
    let second = node.comes("/src/web", Some("one"), Some("2"), &[]).await;
    assert_eq!(second, "web-2", "the first one is still there");
    let its = |folder, conversation| node.store.is_with(folder, conversation);
    assert_eq!(its(web, "one").await.unwrap(), Some(name("web")));
    assert_eq!(its(api, "one").await.unwrap(), None);
    assert_eq!(its(web, "two").await.unwrap(), None);
    node.goes_on("web", "two", &[]).await;
    let its = |folder, conversation| node.store.is_with(folder, conversation);
    assert_eq!(its(web, "one").await.unwrap(), None);
    assert_eq!(its(web, "two").await.unwrap(), Some(name("web")));
    node.store.is_left(&name("web"));
    assert_eq!(node.resume("/src/web", "two").await, "web");
}

/// It gets the mailbox of its window only then, so this has to outlive the node and the mailbox.
#[tokio::test]
async fn a_conversation_comes_for_the_first_time_only_once() {
    let mut node = Node::new().await;
    assert!(!node.store.has_come("one").await.unwrap());
    node.store.comes("one", Some("1"), None).await.unwrap();
    node.store.comes("one", Some("1"), None).await.unwrap();
    node = node.reopen().await;
    assert!(node.store.has_come("one").await.unwrap());
    assert!(!node.store.has_come("two").await.unwrap());
}

/// The node may die right after it. Then the session does not come for the first time any more, and neither
/// the window nor a new session may be faster.
#[tokio::test]
async fn a_conversation_comes_together_with_the_mailbox_that_it_left_behind() {
    let mut node = Node::new().await;
    let (web, folder) = (name("web"), Path::new("/src/web"));
    let window = enters(&mut node.store, folder, None, &[], Some("window"), None);
    assert_eq!(window.await.unwrap(), web);
    let comes = node.store.comes("one", Some("background"), Some(&web));
    comes.await.unwrap();
    assert_eq!(
        node.store.mailboxes().await.unwrap(),
        [(web.clone(), false)]
    );
    node = node.reopen().await;
    assert!(node.store.has_come("one").await.unwrap());
    assert_eq!(node.of_conversation(folder, "one").await, "web");
    let processes = node.store.processes().await.unwrap();
    assert_eq!(processes, [(web, "background".to_owned())]);
}

/// The window is another session from then on, although it had the mailbox first.
#[tokio::test]
async fn a_mailbox_that_went_to_the_background_is_no_longer_that_of_its_window() {
    let mut node = Node::new().await;
    assert_eq!(node.resume("/src/web", "window").await, "web");
    let web = name("web");
    let comes = node.store.comes("one", Some("background"), Some(&web));
    comes.await.unwrap();
    assert_eq!(node.resume("/src/web", "one").await, "web");
    node.leave("web").await;
    assert_eq!(node.resume("/src/web", "window").await, "web-2");
    assert_eq!(node.resume("/src/web", "one").await, "web");
}

/// Nothing of them stays behind.
#[tokio::test]
async fn an_abandoned_mailbox_is_nobodys_any_more() {
    let mut node = Node::new().await;
    node.resume("/src/web", "one").await;
    node.leave("web").await;
    node.wait(DAY * 30).await;
    let its = node.store.mailbox_of(Path::new("/src/web"), "one").await;
    assert_eq!(its.unwrap(), None);
    assert_eq!(node.resume("/src/web", "two").await, "web");
    assert_eq!(node.resume("/src/web", "one").await, "web-2");
}

/// Its mailbox may be somebody else's by the time that it comes back.
#[tokio::test]
async fn a_conversation_of_an_older_bark_does_not_come_for_the_first_time() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("bark.db");
    let key = StoreKey::from_bytes(&[7; 32]);
    let all = Store::migrations();
    let made = all
        .iter()
        .position(|step| step.contains("CREATE TABLE conversations"));
    // As that bark wrote them: today's would name a column that was not there.
    let mut older = all[..made.unwrap()].to_vec();
    let filled = format!(
        "{}; INSERT INTO mailboxes (name, folder, used_at, conversation) VALUES
        ('web', X'2f7372632f776562', 0, 'one'), ('web-2', X'2f7372632f776562', 5, 'one'),
        ('web-3', X'2f7372632f776562', 1, 'one'), ('api', X'2f7372632f617069', 0, NULL)",
        older[older.len() - 1]
    );
    *older.last_mut().unwrap() = &filled;
    let store = Store::open_with(&path, &key, &older).await.unwrap();
    store.close().await.unwrap();
    let store = Store::open(&path, &key).await.unwrap();
    assert!(store.has_come("one").await.unwrap());
    assert!(!store.has_come("two").await.unwrap());
    // The one that a session with it used last is still its own.
    let its = store.mailbox_of(Path::new("/src/web"), "one").await;
    let web = store.leads_to(&name("web-2")).await.unwrap();
    assert_eq!((its.unwrap(), web.is_some()), (web, true));
}

/// Only a hook makes a window stay when its server names an older conversation, and pi has none.
#[tokio::test]
async fn a_window_of_pi_from_an_older_bark_goes_on_with_an_older_session() {
    for (agent, expected) in [("'pi'", "web"), ("'claude'", "web-2"), ("NULL", "web-2")] {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("bark.db");
        let key = StoreKey::from_bytes(&[7; 32]);
        let all = Store::migrations();
        let made = all.iter().position(|it| it.contains("CREATE TABLE owners"));
        let mut older = all[..made.unwrap()].to_vec();
        let filled = format!(
            "{}; INSERT INTO mailboxes (name, folder, used_at, conversation, process, agent) VALUES
            ('web', X'2f7372632f776562', 0, 'older', 'ended', {agent}),
            ('web-2', X'2f7372632f776562', 1, 'newer', 'window', {agent})",
            older[older.len() - 1]
        );
        *older.last_mut().unwrap() = &filled;
        let store = Store::open_with(&path, &key, &older).await.unwrap();
        store.close().await.unwrap();
        let mut store = Store::open(&path, &key).await.unwrap();
        let comer = Comer {
            conversation: Some("older"),
            own: &[name("web-2")],
            process: Some("window"),
            ended: Some("ended"),
            ..Comer::default()
        };
        let entered = store.enter_as(Path::new("/src/web"), &comer).await;
        assert_eq!(entered.unwrap(), name(expected), "{agent}");
    }
}

/// As after `/clear`: nobody had the new conversation before.
#[tokio::test]
async fn a_mailbox_follows_its_session_to_another_conversation() {
    let mut node = Node::new().await;
    node.resume("/src/web", "one").await;
    node.resume("/src/web", "two").await;
    assert_eq!(node.goes_on("web-2", "cleared", &[]).await, None);
    for conversation in ["cleared", "two", "cleared"] {
        node = node.reopen().await;
        assert_eq!(node.resume("/src/web", conversation).await, "web-2");
        assert_eq!(node.resume("/src/web", "one").await, "web");
    }
    // It goes back to the first one, which is its own too.
    assert_eq!(node.goes_on("web-2", "two", &[]).await, None);
    assert_eq!(node.goes_on("nobody", "two", &[]).await, None);
}

/// What a session starts in another folder says the same conversation.
#[tokio::test]
async fn a_conversation_that_is_seen_elsewhere_keeps_its_mailbox() {
    let mut node = Node::new().await;
    node.resume("/src/web", "one").await;
    node.resume("/src/web", "two").await;
    node = node.reopen().await;
    assert_eq!(node.resume("/src/db", "two").await, "db");
    node = node.reopen().await;
    assert_eq!(node.resume("/src/web", "two").await, "web-2");
    assert_eq!(node.resume("/src/web", "one").await, "web");
    assert_eq!(node.resume("/src/db", "two").await, "db");
}

/// Somebody resumes another conversation inside a session. Whoever goes on with the first one gets all that came
/// for it.
#[tokio::test]
async fn a_session_that_goes_on_with_another_conversation_goes_to_its_mailbox() {
    let mut node = Node::new().await;
    node.resume("/src/web", "one").await;
    node.leave("web").await;
    let two = node.comes("/src/web", Some("two"), Some("2"), &[]).await;
    assert_eq!(two, "web-2");
    let (_, waits) = node.handed("web-2").await;
    node.store.confirms(&name("web-2"), "two").await.unwrap();
    assert_eq!(node.goes_on("web-2", "one", &[]).await.unwrap(), "web");
    let all = [(name("web"), true), (name("web-2"), false)];
    assert_eq!(node.store.mailboxes().await.unwrap(), all);
    assert!(node.waiting("web").await.is_empty());
    let mut processes = node.store.processes().await.unwrap();
    processes.sort();
    let its = |own: &str, process: &str| (name(own), process.to_owned());
    assert_eq!(processes, [its("web", "2"), its("web-2", "ended")]);
    assert_eq!(node.resume("/src/web", "two").await, "web-2");
    assert_eq!(node.waiting("web-2").await, [waits]);
}

/// Its hook may say so when its server has just ended. Then its mailbox moves without a session, and the next server finds
/// the new one free.
#[tokio::test]
async fn a_session_that_has_left_takes_no_mailbox_when_its_hook_names_another_conversation() {
    let mut node = Node::new().await;
    node.resume("/src/web", "one").await;
    node.leave("web").await;
    assert_eq!(node.resume("/src/web", "two").await, "web-2");
    node.store.confirms(&name("web-2"), "two").await.unwrap();
    node.leave("web-2").await;
    assert_eq!(node.goes_on("web-2", "one", &[]).await.unwrap(), "web");
    let all = [(name("web"), false), (name("web-2"), false)];
    assert_eq!(node.store.mailboxes().await.unwrap(), all);
    assert_eq!(node.resume("/src/web", "one").await, "web");
}

/// Another session has it, or runs and is not back yet.
#[tokio::test]
async fn a_session_stays_where_it_is_while_the_other_mailbox_is_in_use() {
    let mut node = Node::new().await;
    node.resume("/src/web", "one").await;
    node.resume("/src/web", "two").await;
    let (_, waits) = node.handed("web-2").await;
    assert_eq!(node.goes_on("web-2", "one", &[]).await, None);
    node.leave("web").await;
    assert_eq!(node.goes_on("web-2", "one", &["web"]).await, None);
    assert_eq!(node.waiting("web-2").await, [waits]);
    node = node.reopen().await;
    assert_eq!(node.resume("/src/web", "two").await, "web-2");
    assert_eq!(node.resume("/src/web", "one").await, "web");
}

/// `claude --continue` tells its MCP server a conversation that nobody has, and its hooks the right one a moment
/// later. Until then somebody may write to it, and it may ask something: nobody comes back for that.
#[tokio::test]
async fn what_came_under_a_conversation_that_no_hook_has_named_goes_along() {
    let mut node = Node::new().await;
    node.resume("/src/web", "one").await;
    assert_eq!(node.rename("web", "front").await, Renamed::Done);
    let (_, before) = node.handed("front").await;
    node.leave("front").await;
    assert_eq!(node.resume("/src/web", "wrong").await, "web-2");
    let (_, between) = node.handed("web-2").await;
    let asks = message_from("web-2", "far");
    node.store.queue(from_ref(&asks), DAY).await.unwrap();
    assert_eq!(node.goes_on("web-2", "one", &[]).await.unwrap(), "front");
    assert_eq!(node.waiting("front").await, [before, between]);
    let all = [(name("front"), true)];
    assert_eq!(node.store.mailboxes().await.unwrap(), all);
    assert!(node.leads_to("web-2", "front").await, "an answer finds it");
    assert_eq!(node.entitle("front", "other").await, None, "it was chosen");
    node.wait(DAY).await;
    assert_eq!(node.notices("front").await, 1, "of what it asked");
    node = node.reopen().await;
    assert_eq!(node.resume("/src/web", "wrong").await, "front");
}

/// Otherwise each `claude --continue` would use up a name.
#[tokio::test]
async fn an_empty_mailbox_that_nobody_comes_back_for_goes_away_with_its_name() {
    let mut node = Node::new().await;
    node.resume("/src/web", "one").await;
    for wrong in ["a", "b"] {
        node.leave("web").await;
        assert_eq!(node.resume("/src/web", wrong).await, "web-2");
        assert_eq!(node.goes_on("web-2", "one", &[]).await.unwrap(), "web");
        let all = [(name("web"), true)];
        assert_eq!(node.store.mailboxes().await.unwrap(), all);
        assert_eq!(node.store.leads_to(&name("web-2")).await.unwrap(), None);
    }
}

/// It is that of the session that took it over.
#[tokio::test]
async fn whoever_had_a_mailbox_before_does_not_get_it_back() {
    let mut node = Node::new().await;
    node.resume("/src/web", "one").await;
    node.leave("web").await;
    assert_eq!(node.resume("/src/web", "two").await, "web-2");
    assert_eq!(node.take_over("web-2", "web").await, Renamed::Done);
    node.leave("web").await;
    assert_ne!(node.resume("/src/web", "one").await, "web");
    assert_eq!(node.resume("/src/web", "two").await, "web");
}

/// A new session every day with the same task.
#[tokio::test]
async fn a_new_session_takes_over_the_name_and_the_mail_of_a_closed_one() {
    let mut node = Node::new().await;
    node.resume("/src/web", "one").await;
    assert_eq!(node.rename("web", "front").await, Renamed::Done);
    node.leave("front").await;
    let (_, waits) = node.handed("front").await;
    assert_eq!(node.resume("/src/web", "two").await, "web-2");
    let (_, own) = node.handed("web-2").await;
    let sent = message_from("web-2", "far");
    node.store.queue(from_ref(&sent), DAY).await.unwrap();
    assert_eq!(node.take_over("web-2", "front").await, Renamed::Done);
    assert_eq!(node.waiting("front").await, [waits, own]);
    assert!(node.leads_to("web-2", "front").await, "its old name");
    node.wait(DAY).await;
    assert_eq!(node.notices("front").await, 1, "of what it sent before");
    assert_ne!(node.enter("/src/web").await, "front", "it is in use");
    node.leave("front").await;
    assert_ne!(node.resume("/src/web", "one").await, "front");
    assert_eq!(node.resume("/src/web", "two").await, "front");
}

#[tokio::test]
async fn a_name_that_is_in_use_is_not_taken_over() {
    let mut node = Node::new().await;
    node.enter("/src/web").await;
    node.enter("/src/web").await;
    node.enter("/src/db").await;
    for from in ["web-2", "db"] {
        assert_eq!(node.take_over(from, "web").await, Renamed::Taken);
        assert_eq!(node.take_over(from, "nobody").await, Renamed::Taken);
        assert_eq!(node.take_over(from, from).await, Renamed::Taken);
    }
    assert_eq!(node.take_over("nobody", "web").await, Renamed::Taken);
    node.leave("web").await;
    assert_eq!(node.take_over("web-2", "web").await, Renamed::Done);
    assert_eq!(node.take_over("web", "web").await, Renamed::Taken);
}

/// The mail was written to a session that worked elsewhere, which may come back for it.
#[tokio::test]
async fn d23_a_session_of_another_folder_gets_the_name_of_a_closed_one_and_not_its_mail() {
    let mut node = Node::new().await;
    node.resume("/src/web", "one").await;
    assert_eq!(node.rename("web", "front").await, Renamed::Done);
    let front = node.id("front").await;
    let (_, waits) = node.handed("front").await;
    node.leave("front").await;
    node.enter("/src/db").await;
    let db = node.id("db").await;
    let (_, own) = node.handed("db").await;

    assert_eq!(node.take_over("db", "front").await, Renamed::Done);
    assert_eq!(node.id("front").await, db);
    assert_eq!(node.names().await, ["front", "web-2"]);
    let (_, new) = node.handed("front").await;
    assert_eq!(node.waiting("front").await, [own, new]);
    assert!(node.leads_to("db", "front").await, "its old name");

    assert_eq!(node.resume("/src/web", "one").await, "web-2");
    assert!(node.leads_to("web", "web-2").await, "its first name");
    assert_eq!(node.id("web-2").await, front);
    assert_eq!(node.waiting("web-2").await, [waits]);
    let anew = node.store.named_anew(&name("web-2")).await.unwrap();
    assert_eq!(anew, Some(Anew::Moved), "it knows another name");
}

/// It would pour the mailbox into itself and delete it.
#[tokio::test]
async fn a_mailbox_does_not_take_itself_over() {
    let mut node = Node::new().await;
    node.resume("/src/web", "one").await;
    let (_, waits) = node.handed("web").await;
    node.leave("web").await;
    assert_eq!(node.take_over("web", "web").await, Renamed::Taken);
    assert_eq!(node.waiting("web").await, [waits]);
}

/// The name that the closed one gets is none that leads elsewhere, and whoever knew it by that finds it.
#[tokio::test]
async fn d23_a_closed_mailbox_that_loses_its_name_gets_the_next_one_of_its_folder() {
    let mut node = Node::new().await;
    node.resume("/src/web", "one").await;
    assert_eq!(node.enter("/src/web").await, "web-2");
    assert_eq!(node.rename("web-2", "back").await, Renamed::Done);
    node.leave("web").await;
    node.enter("/src/db").await;
    assert_eq!(node.take_over("db", "web").await, Renamed::Done);
    assert_eq!(node.resume("/src/web", "one").await, "web-3");
    assert!(node.leads_to("web-2", "back").await);
}

#[tokio::test]
async fn d23_the_id_of_a_mailbox_stays_and_its_name_may_change() {
    let mut node = Node::new().await;
    node.resume("/src/web", "one").await;
    let id = node.id("web").await;
    assert_ne!(node.enter("/src/web").await, "web");
    assert_ne!(node.id("web-2").await, id);
    assert_eq!(node.rename("web", "front").await, Renamed::Done);
    assert_eq!(node.id("front").await, id);
    assert_eq!(node.store.id_of(&name("web")).await.unwrap(), None);
    node = node.reopen().await;
    assert_eq!(node.resume("/src/web", "one").await, "front");
    assert_eq!(node.id("front").await, id);
    assert!(node.ends("front").await);
    assert_eq!(node.store.id_of(&name("front")).await.unwrap(), None);
    assert_eq!(node.resume("/src/web", "one").await, "front");
    assert_eq!(node.id("front").await, id, "after it was closed");
    let all = node.store.with_ids().await.unwrap();
    let web = (name("web-2"), node.id("web-2").await);
    assert_eq!(all, [(name("front"), id), web]);
}

/// It is the same session as before, and what it wrote says so.
#[tokio::test]
async fn d23_a_session_that_takes_over_a_mailbox_keeps_its_own_id() {
    let mut node = Node::new().await;
    node.resume("/src/web", "one").await;
    let (_, waits) = node.handed("web").await;
    node.leave("web").await;
    node.resume("/src/web", "two").await;
    let own = node.id("web-2").await;
    assert_eq!(node.take_over("web-2", "web").await, Renamed::Done);
    assert_eq!(node.id("web").await, own);
    assert_eq!(node.waiting("web").await, [waits]);
}

/// Here the session is the one from before, and the mailbox that it leaves was only for a moment.
#[tokio::test]
async fn d23_a_session_that_goes_on_with_a_conversation_has_the_id_of_its_mailbox() {
    let mut node = Node::new().await;
    node.resume("/src/web", "one").await;
    assert_eq!(node.goes_on("web", "one", &[]).await, None);
    let id = node.id("web").await;
    node.leave("web").await;
    node.resume("/src/web", "two").await;
    node.handed("web-2").await;
    let went = node.goes_on("web-2", "one", &[]).await;
    assert_eq!(went.as_deref(), Some("web"));
    assert_eq!(node.id("web").await, id);
}

/// A database of 0.3.0, with what that one leaves in it.
#[tokio::test]
async fn d23_mailboxes_from_before_get_an_id_each_and_keep_it() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("bark.db");
    let store_key = StoreKey::from_bytes(&[7; 32]);
    let all = Store::migrations();
    let at = all.iter().position(|it| it.contains(" id TEXT")).unwrap();
    let at = all[at..]
        .iter()
        .position(|it| it.contains("uuid7"))
        .unwrap()
        + at;
    let mut older = all[..at].to_vec();
    let rows = (1..=50).map(|number| format!("({number}, 'web-{number}', X'2f776562', 0)"));
    let rows = rows.collect::<Vec<_>>().join(", ");
    let filled = format!(
        "{}; INSERT INTO mailboxes (position, name, folder, used_at) VALUES {rows};
        INSERT INTO closed (position, name, folder, used_at, pairings_seen, conversation, unheard)
            VALUES (51, 'front', X'2f', 1, 0, 'one', 0), (52, 'back', X'2f', 1, 0, 'two', 0);
        INSERT INTO owners VALUES ('one', X'2f', 51, 1), ('two', X'2f', 52, 1)",
        older[at - 1]
    );
    older[at - 1] = &filled;
    let store = Store::open_with(&path, &store_key, &older).await.unwrap();
    store.close().await.unwrap();
    let ids = async || {
        let mut store = Store::open(&path, &store_key).await.unwrap();
        for conversation in ["one", "two"] {
            let comer = Comer {
                conversation: Some(conversation),
                ..Comer::default()
            };
            store.enter_as(Path::new("/"), &comer).await.unwrap();
        }
        store.with_ids().await.unwrap()
    };
    let first = ids().await;
    assert_eq!(first.len(), 52);
    let different: HashSet<_> = first.iter().map(|(_, id)| id.end()).collect();
    assert_eq!(different.len(), 52);
    assert_eq!(ids().await, first);
    // Nobody noted when their sessions came.
    let store = Store::open(&path, &store_key).await.unwrap();
    let origins = store.origins().await.unwrap();
    // `web-1` is none that the folder gives.
    assert_eq!(origins.len(), 49);
    let is_unknown = |its: &Origin| its.folder == "/web" && its.came_at.is_none();
    assert!(origins.iter().all(|(_, its)| is_unknown(its)));
}

/// Nothing else tells `web` from `web-2`. A chosen name says enough, and its folder is nobody's business.
#[tokio::test]
async fn a_mailbox_with_a_name_of_its_folder_has_that_and_when_its_session_came() {
    let mut node = Node::new().await;
    node.resume("/src/web", "one").await;
    node.wait(HOUR).await;
    node.resume("/src/web", "two").await;
    node.resume("/src/api", "three").await;
    assert_eq!(node.rename("api", "front").await, Renamed::Done);
    let both = |first, second| {
        let its = |name: &str, came| (name.to_owned(), "/src/web".to_owned(), Some(came));
        [its("web", first), its("web-2", second)]
    };
    assert_eq!(node.origins().await, both(HOUR, Duration::ZERO));

    // Whoever goes on with a conversation is not new, also after the mailbox has closed and the node has started again.
    assert!(node.ends("web").await);
    node.wait(HOUR).await;
    assert_eq!(node.origins().await, both(HOUR, HOUR)[1..]);
    node = node.reopen().await;
    assert_eq!(node.resume("/src/web", "one").await, "web");
    assert_eq!(node.origins().await, both(HOUR * 2, HOUR));
}

/// What somebody chose says enough, also if bark could have made it. So does the title of a session.
#[tokio::test]
async fn a_chosen_name_that_looks_like_one_of_the_folder_has_no_origin() {
    let mut node = Node::new().await;
    node.resume("/src/web", "one").await;
    node.resume("/src/web", "two").await;
    assert_eq!(node.rename("web-2", "web-7").await, Renamed::Done);
    assert_eq!(node.entitle("web", "web").await, None);
    assert_eq!(node.origins().await, []);
    assert_eq!(node.names().await, ["web", "web-7"]);
}

/// The one who takes over a mailbox is not the one who had it.
#[tokio::test]
async fn a_session_that_takes_over_a_mailbox_brings_its_own_time() {
    let mut node = Node::new().await;
    node.resume("/src/web", "one").await;
    node.wait(HOUR).await;
    node.resume("/src/web", "two").await;
    node.leave("web").await;
    assert_eq!(node.take_over("web-2", "web").await, Renamed::Done);
    assert_eq!(node.origins().await, []);
    // Its name is a chosen one until somebody of another folder takes that. Then it has one of its folder again.
    node.wait(HOUR).await;
    node.leave("web").await;
    node.resume("/src/api", "three").await;
    assert_eq!(node.take_over("api", "web").await, Renamed::Done);
    let own = node.resume("/src/web", "two").await;
    assert_ne!(own, "web");
    assert_eq!(node.origins().await, [(own, "/src/web".into(), Some(HOUR))]);
}

/// Its program names no conversation, so the next session gets the mailbox of the last one.
#[tokio::test]
async fn a_session_that_follows_another_one_is_new() {
    let mut node = Node::new().await;
    node.enter("/src/web").await;
    let message = node.handed("web").await;
    assert_eq!(message.0, Received::Accepted);
    node.leave("web").await;
    node.wait(HOUR).await;
    assert_eq!(node.enter("/src/web").await, "web");
    let its = ("web".into(), "/src/web".into(), Some(Duration::ZERO));
    assert_eq!(node.origins().await, [its]);
    node.wait(HOUR).await;
    node.leave("web").await;
    assert_eq!(node.come_back("/src/web", "web").await, "web");
    assert_eq!(node.origins().await[0].2, Some(HOUR));
}

/// Which agent program each mailbox had last, by name.
async fn agents(node: &Node) -> Vec<(String, Option<String>)> {
    let key = key(1).machine_key();
    let mailboxes = node.store.unended(&key).await.unwrap().mailboxes;
    let agent = |load: Load| (load.name.to_string(), load.agent.map(|it| it.to_string()));
    mailboxes.into_iter().map(agent).collect()
}

fn agent(name: &str) -> AgentName {
    name.parse().unwrap()
}

/// A session says which agent program it is when it enters. The mailbox keeps that of its last session, also
/// while it has none and over a start of the node.
#[tokio::test]
async fn the_agent_of_a_mailbox_is_that_of_its_last_session() {
    let mut node = Node::new().await;
    let folder = Path::new("/src/web");
    let (web, codex, claude) = (name("web"), agent("codex"), agent("claude"));
    let entered = enters(&mut node.store, folder, None, &[], Some("1"), Some(&codex));
    assert_eq!(entered.await.unwrap(), web);
    // One that an older session entered, or a program that bark does not know.
    let other = enters(&mut node.store, folder, None, &[], Some("2"), None);
    assert_eq!(other.await.unwrap(), name("web-2"));
    let both = [("web".into(), Some("codex".into())), ("web-2".into(), None)];
    assert_eq!(agents(&node).await, both);
    node.leave("web").await;
    node = node.reopen().await;
    assert_eq!(agents(&node).await, both);
    // What the next one says counts, also when it says nothing. From the same step on.
    let said = [
        (Some(&claude), Some("claude")),
        (None, None),
        (Some(&codex), Some("codex")),
    ];
    for (said, shown) in said {
        let entered = enters(&mut node.store, folder, Some(&web), &[], Some("3"), said).await;
        assert_eq!(entered.unwrap(), web);
        assert_eq!(agents(&node).await[0].1.as_deref(), shown);
        node.leave("web").await;
    }
    assert_eq!(agents(&node).await[1].1, None);
}

/// A session may learn which agent program it is after it entered. Then it says so, and its mailbox has the
/// word from then on. That is no step of a message.
#[tokio::test]
async fn a_session_says_its_agent_after_it_entered() {
    let mut node = Node::new().await;
    let (codex, claude) = (agent("codex"), agent("claude"));
    for (folder, said) in [("/src/web", None), ("/src/api", Some(&claude))] {
        let entered = enters(
            &mut node.store,
            Path::new(folder),
            None,
            &[],
            Some("1"),
            said,
        );
        entered.await.unwrap();
    }
    let before = node.store.last_step().await.unwrap();
    node.store.says(&name("web"), &codex).await.unwrap();
    let both = [
        ("api".into(), Some("claude".into())),
        ("web".into(), Some("codex".into())),
    ];
    assert_eq!(agents(&node).await, both);
    assert_eq!(node.store.last_step().await.unwrap(), before);
    // Nobody has that name: nothing changes, and it is no failure.
    node.store.says(&name("nobody"), &codex).await.unwrap();
    assert_eq!(agents(&node).await, both);
    node.leave("web").await;
    node = node.reopen().await;
    assert_eq!(agents(&node).await, both);
    // Again, and another word: the last one counts.
    node.store.says(&name("web"), &claude).await.unwrap();
    assert_eq!(agents(&node).await[1].1.as_deref(), Some("claude"));
    assert_eq!(agents(&node).await[0].1.as_deref(), Some("claude"));
}

/// The session keeps what it is when it takes the name and the mail of a closed one.
#[tokio::test]
async fn the_agent_goes_along_when_a_session_takes_over_a_mailbox() {
    let mut node = Node::new().await;
    let folder = Path::new("/src/web");
    let (claude, codex) = (agent("claude"), agent("codex"));
    let closed = enters(&mut node.store, folder, None, &[], None, Some(&claude));
    assert_eq!(closed.await.unwrap(), name("web"));
    let own = enters(&mut node.store, folder, None, &[], None, Some(&codex));
    assert_eq!(own.await.unwrap(), name("web-2"));
    node.leave("web").await;
    assert_eq!(node.take_over("web-2", "web").await, Renamed::Done);
    assert_eq!(agents(&node).await, [("web".into(), Some("codex".into()))]);
}

/// A database of 0.2.0 has no agent for any mailbox, and gets one when a session says it.
#[tokio::test]
async fn a_database_of_an_older_bark_has_no_agents_and_takes_them() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("bark.db");
    let store_key = StoreKey::from_bytes(&[7; 32]);
    // The nine steps that 0.2.0 had, and a mailbox as it wrote one.
    let mut older = Store::migrations()[..9].to_vec();
    let filled = format!(
        "{}; INSERT INTO mailboxes (name, folder, used_at) VALUES ('web', X'2f7372632f776562', 0)",
        older[8]
    );
    older[8] = &filled;
    Store::open_with(&path, &store_key, &older)
        .await
        .unwrap()
        .close()
        .await
        .unwrap();
    let mut store = Store::open(&path, &store_key).await.unwrap();
    let own = key(1).machine_key();
    let loads = store.unended(&own).await.unwrap().mailboxes;
    assert_eq!(loads.len(), 1);
    assert_eq!((loads[0].name.as_str(), &loads[0].agent), ("web", &None));
    let web = name("web");
    let codex = agent("codex");
    let entered = enters(
        &mut store,
        Path::new("/src/web"),
        Some(&web),
        &[],
        None,
        Some(&codex),
    )
    .await;
    assert_eq!(entered.unwrap(), web);
    let loads = store.unended(&own).await.unwrap().mailboxes;
    assert_eq!(loads[0].agent, Some(codex));
}

#[tokio::test]
async fn the_process_of_a_mailbox_is_that_of_its_last_session() {
    let mut node = Node::new().await;
    let web = name("web");
    assert_eq!(node.store.process_of(&web).await.unwrap(), None);
    let folder = Path::new("/src/web");
    let entered = enters(&mut node.store, folder, None, &[], Some("1"), None).await;
    assert_eq!(entered.unwrap(), web);
    assert_eq!(node.rename("web", "front").await, Renamed::Done);
    node = node.reopen().await;
    for its in ["web", "front"] {
        let process = node.store.process_of(&name(its)).await.unwrap();
        assert_eq!(process.as_deref(), Some("1"), "{its}");
    }
    // From the same step on, because the node may die right after it.
    for (process, front) in [(Some("2"), name("front")), (None, name("web"))] {
        node.leave("front").await;
        let entered = enters(&mut node.store, folder, Some(&front), &[], process, None).await;
        assert_eq!(entered.unwrap(), name("front"));
        let its = node.store.process_of(&web).await.unwrap();
        assert_eq!(its.as_deref(), process);
    }
}

/// The node asks before it takes one for that of a session that runs.
#[tokio::test]
async fn a_closed_mailbox_still_says_which_process_its_last_session_was() {
    let mut node = Node::new().await;
    let web = node.comes("/src/web", Some("one"), Some("window"), &[]);
    assert_eq!(web.await, "web");
    assert!(node.ends("web").await);
    let process = node.store.process_of(&name("web")).await.unwrap();
    assert_eq!(process.as_deref(), Some("window"));
}

/// Two closed ones have the same name. Whoever writes to it hears of the last one.
#[tokio::test]
async fn how_long_a_name_is_closed_is_said_of_the_last_one_that_had_it() {
    let mut node = Node::new().await;
    for conversation in ["one", "two"] {
        node.wait(DAY).await;
        assert_eq!(node.resume("/src/web", conversation).await, "web");
        assert!(node.ends("web").await);
    }
    node.wait(DAY * 3).await;
    let closed = node.store.closed_for(&name("web")).await.unwrap();
    assert_eq!(closed, Some(DAY * 3));
}

#[test]
fn a_title_becomes_a_name() {
    let named = |title: &str, number| title_name(title, number).map(|name| name.to_string());
    let long = "x".repeat(200);
    for (title, name) in [
        ("Fix the login!", Some("fix-the-login")),
        ("  --api_v1.2 -- (new) ", Some("api_v1.2-new")),
        ("..hidden", Some("hidden")),
        ("a@b/c\nd\u{202e}e", Some("a-b-c-d-e")),
        ("", None),
        ("日本", None),
        ("...", None),
        ("The user", Some("the-user")),
        ("USER", None),
        ("Claude Code", None),
    ] {
        assert_eq!(named(title, 1).as_deref(), name, "{title}");
    }
    assert_eq!(named("front", 2).as_deref(), Some("front-2"));
    let cut = named(&long, 12).unwrap();
    assert!(cut.ends_with("x-12") && cut.len() == NAME_MAX, "{cut}");
}

#[tokio::test]
async fn a_title_names_a_mailbox_unless_somebody_chose_its_name() {
    let mut node = Node::new().await;
    node.enter("/src/web").await;
    assert_eq!(node.entitle("web", "Front").await.as_deref(), Some("front"));
    assert_eq!(node.entitle("front", "Front").await, None, "it has it");
    assert_eq!(node.entitle("front", "日本").await, None);
    assert_eq!(node.entitle("nobody", "other").await, None);
    assert_eq!(
        node.entitle("front", "front 2").await.as_deref(),
        Some("front-2")
    );
    // The number was a part of the title.
    assert_eq!(
        node.entitle("front-2", "front").await.as_deref(),
        Some("front")
    );
    node.rename("front", "front").await;
    assert_eq!(node.entitle("front", "other").await, None, "chosen");
    node.rename("front", "web").await;
    assert_eq!(node.entitle("web", "other").await, None, "chosen as well");
    // The next session there chose nothing.
    node.leave("web").await;
    assert_eq!(node.enter("/src/web").await, "web");
    assert_eq!(node.entitle("web", "other").await.as_deref(), Some("other"));
    assert!(node.store.leads_to(&name("web")).await.unwrap().is_some());
    node = node.reopen().await;
    assert_eq!(node.entitle("other", "more").await.as_deref(), Some("more"));
}

/// Whoever passes the title on may have no way to say so to the session. Then the name is still to hear.
#[tokio::test]
async fn a_session_hears_once_that_its_title_named_its_mailbox() {
    let mut node = Node::new().await;
    node.enter("/src/web").await;
    let front = name("front");
    let named = node.entitle_as("web", "front", false).await;
    assert_eq!(named.as_deref(), Some("front"));
    // Once more, by the next one that cannot say it either.
    assert_eq!(node.entitle_as("front", "Front!", false).await, None);
    assert!(node.store.named_anew(&front).await.unwrap().is_some());
    assert!(
        !node.store.named_anew(&front).await.unwrap().is_some(),
        "once"
    );
    // Whoever can say it gets it as if the title were new.
    node.entitle_as("front", "back", false).await;
    let said = node.entitle("back", "back").await;
    assert_eq!(said.as_deref(), Some("back"));
    assert_eq!(node.entitle("back", "back").await, None, "once");
    assert!(
        !node
            .store
            .named_anew(&name("back"))
            .await
            .unwrap()
            .is_some()
    );
    // One that is said at once is not to hear, and neither is one that did not change.
    assert_eq!(
        node.entitle("back", "front").await.as_deref(),
        Some("front")
    );
    assert!(!node.store.named_anew(&front).await.unwrap().is_some());
    assert_eq!(node.enter("/src/api").await, "api");
    assert_eq!(node.entitle_as("api", "api", false).await, None);
    assert!(!node.store.named_anew(&name("api")).await.unwrap().is_some());
}

/// Its mailbox opened under another name, and then its title says just that one.
#[tokio::test]
async fn a_title_that_says_the_name_of_the_mailbox_hides_nothing_that_is_to_hear() {
    for hears in [false, true] {
        let mut node = Node::new().await;
        node.resume("/src/web", "one").await;
        assert!(node.ends("web").await);
        node.resume("/src/web", "two").await;
        assert_eq!(node.resume("/src/web", "one").await, "web-2");
        let said = node.entitle_as("web-2", "web 2", hears).await;
        assert_eq!(said.as_deref(), hears.then_some("web-2"));
        let is_to_hear = node
            .store
            .named_anew(&name("web-2"))
            .await
            .unwrap()
            .is_some();
        assert_eq!(is_to_hear, !hears);
    }
}

/// Its session is still in the mailbox that it had, so nobody may say that it went to another one.
#[tokio::test]
async fn a_session_whose_mailbox_got_an_old_name_back_hears_that_this_is_from_its_title() {
    let mut node = Node::new().await;
    node.enter("/src/web").await;
    node.entitle("web", "front").await;
    node.entitle_as("front", "back", false).await;
    let named = node.entitle_as("back", "front", false).await;
    assert_eq!(named.as_deref(), Some("front"));
    let front = name("front");
    let why = node.store.named_anew(&front).await.unwrap();
    assert_eq!(why, Some(Anew::Titled));
    assert_eq!(node.store.named_anew(&front).await.unwrap(), None, "once");
}

/// The user may have named the wrong session, and named it back before anybody prompted it.
#[tokio::test]
async fn a_name_that_a_session_never_heard_is_free_when_it_gets_another() {
    let front = name("front");
    for how in ["title", "said title", "rename", "take over", "goes on"] {
        let mut node = Node::new().await;
        node.resume("/src/web", "one").await;
        node.leave("web").await;
        assert_eq!(node.resume("/src/web", "two").await, "web-2");
        assert_eq!(
            node.entitle_as("web-2", "front", false).await.as_deref(),
            Some("front")
        );
        match how {
            "title" => drop(node.entitle_as("front", "back", false).await),
            "said title" => drop(node.entitle("front", "back").await),
            "rename" => drop(node.rename("front", "back").await),
            "take over" => assert_eq!(node.take_over("front", "web").await, Renamed::Done),
            _ => {
                let went = node.store.goes_on(&front, "one", &[], "ended", true).await;
                assert_eq!(went.unwrap(), Some(name("web")));
            }
        }
        assert_eq!(node.store.leads_to(&front).await.unwrap(), None, "{how}");
        // The one before that was known, and leads on.
        let web_2 = node.store.leads_to(&name("web-2")).await.unwrap();
        assert!(web_2.is_some(), "{how}");
        assert_eq!(node.enter("/src/api").await, "api");
        let named = node.entitle_as("api", "front", false).await;
        assert_eq!(named.as_deref(), Some("front"), "{how}");
    }
}

#[tokio::test]
async fn a_name_that_others_may_know_leads_on() {
    // Its session heard it, or it had it before.
    for is_heard_first in [true, false] {
        let mut node = Node::new().await;
        node.enter("/src/web").await;
        node.entitle_as("web", "front", false).await;
        assert!(
            node.store
                .named_anew(&name("front"))
                .await
                .unwrap()
                .is_some()
        );
        if !is_heard_first {
            node.entitle_as("front", "back", false).await;
            node.entitle_as("back", "front", false).await;
        }
        node.entitle_as("front", "other", false).await;
        let its = node.store.leads_to(&name("other")).await.unwrap();
        for known in ["web", "front"] {
            let leads = node.store.leads_to(&name(known)).await.unwrap();
            assert_eq!(leads, its, "{known}, {is_heard_first}");
        }
        assert_eq!(node.store.leads_to(&name("back")).await.unwrap(), None);
    }
}

/// It has not heard the name of the mailbox that it goes on with either, but others have known that for days.
#[tokio::test]
async fn the_name_of_a_mailbox_from_before_leads_on_after_a_title_while_idle() {
    for title in [None, Some("front")] {
        let mut node = Node::new().await;
        node.resume("/src/web", "one").await;
        let before = match title {
            Some(title) => node.entitle("web", title).await.unwrap(),
            None => "web".into(),
        };
        node.leave(&before).await;
        let own = name(&node.resume("/src/web", "two").await);
        let went = (node.store).goes_on(&own, "one", &[], "ended", false);
        assert_eq!(went.await.unwrap(), Some(name(&before)));
        let named = node.entitle_as(&before, "back", false).await;
        assert_eq!(named.as_deref(), Some("back"));
        assert!(node.leads_to(&before, "back").await, "{before}");
    }
}

/// A message woke the session, which answered before anybody prompted it. Or one came that nobody has read.
#[tokio::test]
async fn a_name_that_stands_on_a_message_leads_on_although_its_session_never_heard_it() {
    for sends in [true, false] {
        let mut node = Node::new().await;
        node.enter("/src/web").await;
        node.entitle_as("web", "front", false).await;
        if sends {
            node.asks("front").await;
        } else {
            node.handed("front").await;
        }
        node.entitle_as("front", "back", false).await;
        assert!(node.leads_to("front", "back").await, "{sends}");
    }
}

/// It closes and opens with the name that it had.
#[tokio::test]
async fn a_name_that_was_only_tried_is_no_better_known_after_the_mailbox_was_closed() {
    let mut node = Node::new().await;
    node.resume("/src/web", "one").await;
    node.entitle_as("web", "front", false).await;
    // No sooner: until then its name from before leads there.
    node.wait(Duration::from_hours(8 * 24)).await;
    assert!(node.ends("front").await);
    assert_eq!(node.resume("/src/web", "one").await, "front");
    node.entitle_as("front", "back", false).await;
    assert_eq!(node.store.leads_to(&name("front")).await.unwrap(), None);
}

/// Its session may come back for the mail.
#[tokio::test]
async fn a_title_never_takes_the_mailbox_of_a_closed_session() {
    let mut node = Node::new().await;
    for (own, named) in [("web", "front"), ("web-2", "front-2")] {
        assert_eq!(node.enter("/src/web").await, own);
        assert_eq!(node.entitle(own, "front").await.as_deref(), Some(named));
    }
    node.leave("front").await;
    assert_eq!(
        node.entitle("front-2", "front").await,
        None,
        "it stays that"
    );
    node.leave("front-2").await;
    let new = node.enter("/src/web").await;
    assert_eq!(
        node.entitle(&new, "front").await.as_deref(),
        Some("front-3")
    );
}

#[tokio::test]
async fn a_mailbox_that_is_held_is_not_free() {
    let mut node = Node::new().await;
    node.enter("/src/web").await;
    node.leave("web").await;
    let (web, folder) = (name("web"), Path::new("/src/web"));
    let held = [web.clone()];
    let other = enters(&mut node.store, folder, Some(&web), &held, None, None).await;
    assert_eq!(other.unwrap(), name("web-2"));
    let own = enters(&mut node.store, folder, Some(&web), &[], None, None).await;
    assert_eq!(own.unwrap(), web);
}

impl Node {
    /// Machine 2 says how this one ended.
    async fn ended(&mut self, id: MessageId, end: End) {
        let receipt = Receipt { id, end };
        self.store.ended(&other(), receipt).await.unwrap();
    }

    /// A question from this mailbox to machine 2, which has dealt with it.
    async fn asks(&mut self, from: &str) -> MessageId {
        let question = question(from);
        let id = question.message().id;
        self.store.queue(&[question], DAY * 30).await.unwrap();
        self.store.accepted(&other(), id).await.unwrap();
        self.ended(id, End::Acked).await;
        id
    }

    /// Which mailbox gets the answer that `machine` sends to this name. `None` if it is refused.
    async fn answered(&mut self, machine: u8, to: &str, question: MessageId) -> Option<String> {
        let answer = key(machine).sign(draft("api", to, Some(question)));
        let (to, by) = (name(to), key(machine).machine_key());
        let said = self.store.goes_to(&to, &by, Some(question)).await.unwrap();
        let received = self.store.handed(&answer, DAY * 30, &LIMITS).await.unwrap();
        let mut got = Vec::new();
        for (mailbox, _) in self.store.mailboxes().await.unwrap() {
            if self
                .waiting(mailbox.as_str())
                .await
                .contains(&answer.message().id)
            {
                got.push(mailbox);
            }
        }
        let Some(mailbox) = got.pop() else {
            assert_eq!((received, said), (UNKNOWN, None));
            return None;
        };
        assert_eq!(got, [], "only one has it");
        let its = self.store.leads_to(&mailbox).await.unwrap();
        assert_eq!((received, said), (Received::Accepted, its));
        Some(mailbox.to_string())
    }

    /// `web` asks, is `front` from then on, and nobody passes on its old name any more.
    async fn asked_and_renamed() -> (Self, MessageId) {
        let mut node = Self::new().await;
        node.enter("/src/web").await;
        let question = node.asks("web").await;
        assert_eq!(node.rename("web", "front").await, Renamed::Done);
        node.wait(DAY * 7).await;
        (node.reopen().await, question)
    }
}

#[tokio::test]
async fn d22_an_answer_goes_to_the_mailbox_that_asked_not_to_who_has_its_name_now() {
    let (mut node, question) = Node::asked_and_renamed().await;
    assert_eq!(node.handed("web").await.0, UNKNOWN);
    let to = node.answered(2, "web", question).await;
    assert_eq!(to.as_deref(), Some("front"), "its name leads nowhere");
    assert_eq!(node.enter("/other/web").await, "web");
    let to = node.answered(2, "web", question).await;
    assert_eq!(to.as_deref(), Some("front"), "its name is another's");
    // Anything else goes by the name.
    let (_, id) = node.handed("web").await;
    assert_eq!(node.waiting("web").await, [id]);
}

/// A machine that learnt the id of a message would choose a mailbox with it.
#[tokio::test]
async fn d22_only_an_answer_from_the_machine_that_was_asked_to_that_question_counts() {
    let (mut node, question) = Node::asked_and_renamed().await;
    let others = [(1, question), (3, question), (2, MessageId::random())];
    for (machine, id) in others {
        assert_eq!(node.answered(machine, "web", id).await, None);
    }
    assert_eq!(node.enter("/other/web").await, "web");
    for (machine, id) in others {
        let to = node.answered(machine, "web", id).await;
        assert_eq!(to.as_deref(), Some("web"), "by the name");
    }
}

/// One may tell somebody else what the question was answered with.
#[tokio::test]
async fn d22_an_answer_to_another_name_goes_by_that_name() {
    let (mut node, question) = Node::asked_and_renamed().await;
    node.enter("/src/db").await;
    let to = node.answered(2, "db", question).await;
    assert_eq!(to.as_deref(), Some("db"));
    assert_eq!(node.answered(2, "nobody", question).await, None);
    let to = node.answered(2, "front", question).await;
    assert_eq!(to.as_deref(), Some("front"));
}

/// The mailbox that asked is gone after 30 days without a session.
#[tokio::test]
async fn d23_an_answer_to_a_mailbox_that_is_gone_goes_to_nobody_else() {
    let mut node = Node::new().await;
    node.enter("/src/web").await;
    node.leave("web").await;
    node.wait(DAY * 29).await;
    let question = node.asks("web").await;
    node.wait(DAY).await;
    assert_eq!(node.answered(2, "web", question).await, None);
    assert_eq!(node.enter("/other/web").await, "web");
    assert_eq!(node.answered(2, "web", question).await, None);
}

/// It has the question too.
#[tokio::test]
async fn d22_who_takes_a_mailbox_over_gets_the_answers_to_it() {
    let mut node = Node::new().await;
    node.resume("/src/web", "one").await;
    let question = node.asks("web").await;
    node.leave("web").await;
    assert_eq!(node.resume("/src/web", "two").await, "web-2");
    let own = node.asks("web-2").await;
    assert_eq!(node.take_over("web-2", "web").await, Renamed::Done);
    node.wait(DAY * 7).await;
    for (asked_as, question) in [("web", question), ("web-2", own)] {
        let to = node.answered(2, asked_as, question).await;
        assert_eq!(to.as_deref(), Some("web"), "{asked_as}");
    }
}

/// It asked before it went back to an older conversation, and that mailbox waits for the one that it
/// left.
#[tokio::test]
async fn d22_an_answer_stays_with_the_conversation_that_asked() {
    let mut node = Node::new().await;
    assert_eq!(node.resume("/src/web", "one").await, "web");
    node.leave("web").await;
    assert_eq!(node.resume("/src/web", "two").await, "web-2");
    node.goes_on("web-2", "two", &[]).await;
    let question = node.asks("web-2").await;
    let went = node.goes_on("web-2", "one", &[]).await;
    assert_eq!(went.as_deref(), Some("web"));
    let to = node.answered(2, "web-2", question).await;
    assert_eq!(to.as_deref(), Some("web-2"));
}

/// Everything that a mailbox had, such as its messages, names it by its number. A new one with an old number
/// would have all that.
#[tokio::test]
async fn the_number_of_a_mailbox_is_never_given_again() {
    let mut node = Node::new().await;
    node.enter("/src/a").await;
    node.enter("/src/b").await;
    let position = async |node: &Node, of: &str| {
        let position = node.store.leads_to(&name(of)).await.unwrap();
        position.unwrap()
    };
    let last = position(&node, "b").await;
    node.leave("b").await;
    node.wait(DAY * 30).await;
    assert_eq!(node.store.leads_to(&name("b")).await.unwrap(), None);
    node.enter("/src/c").await;
    assert_eq!(position(&node, "c").await, last + 1);
    node.leave("c").await;
    node.wait(DAY * 30).await;
    node = node.reopen().await;
    node.enter("/src/d").await;
    assert_eq!(position(&node, "d").await, last + 2, "also after a start");
}

/// Nothing of it is in the way of others. Whoever goes on with its conversation has it again, under its number.
#[tokio::test]
async fn an_empty_mailbox_closes_with_its_session_and_opens_again_with_its_conversation() {
    let mut node = Node::new().await;
    assert_eq!(node.resume("/src/web", "one").await, "web");
    let number = node.store.leads_to(&name("web")).await.unwrap();
    assert!(!node.closes("web").await, "its session is connected");
    assert!(node.ends("web").await);
    assert!(node.names().await.is_empty());
    assert_eq!(node.store.leads_to(&name("web")).await.unwrap(), None);
    assert!(!node.closes("web").await, "it is closed");
    node = node.reopen().await;
    assert_eq!(node.resume("/src/web", "one").await, "web");
    assert_eq!(node.store.leads_to(&name("web")).await.unwrap(), number);
    assert_eq!(node.names().await, ["web"]);
    // The next one gets the name, but nothing else.
    assert!(node.ends("web").await);
    assert_eq!(node.resume("/src/web", "two").await, "web");
    assert_ne!(node.store.leads_to(&name("web")).await.unwrap(), number);
}

/// Nothing tells the sessions of a program apart that names no conversation. The next one goes on with the last.
#[tokio::test]
async fn of_several_closed_mailboxes_a_session_without_a_conversation_gets_the_last_one() {
    let mut node = Node::new().await;
    for expected in ["web", "web-2", "web-3"] {
        assert_eq!(node.enter("/src/web").await, expected);
    }
    for ends in ["web-3", "web", "web-2"] {
        node.wait(Duration::from_secs(1)).await;
        assert!(node.ends(ends).await);
    }
    for expected in ["web-2", "web", "web-3"] {
        assert_eq!(node.enter("/src/web").await, expected);
    }
}

/// The one that had the old name has ended, and the next one never knew it.
#[tokio::test]
async fn a_session_does_not_hear_the_new_name_of_the_mailbox_of_another() {
    let mut node = Node::new().await;
    assert_eq!(node.enter("/src/web").await, "web");
    let its = node.store.leads_to(&name("web")).await.unwrap();
    assert!(node.ends("web").await);
    assert_eq!(node.resume("/src/web", "one").await, "web");
    assert_eq!(node.enter("/src/web").await, "web-2");
    assert_eq!(node.store.leads_to(&name("web-2")).await.unwrap(), its);
    assert!(
        !node
            .store
            .named_anew(&name("web-2"))
            .await
            .unwrap()
            .is_some()
    );
}

/// After a start of the node no session is connected, and most of them run.
#[tokio::test]
async fn only_the_mailbox_of_a_session_that_has_ended_closes() {
    let mut node = Node::new().await;
    for expected in ["web", "web-2", "web-3"] {
        assert_eq!(node.resume("/src/web", expected).await, expected);
    }
    node = node.reopen().await;
    assert!(node.closes("web-2").await);
    assert_eq!(node.names().await, ["web", "web-3"]);
}

/// All of it is for the session, which may come back for it. Once it is over, the mailbox can close.
#[tokio::test]
async fn a_mailbox_with_something_left_in_it_stays() {
    let mut node = Node::new().await;
    for (what, session) in ["mail", "sent", "open", "refused", "expired"]
        .into_iter()
        .zip(["one", "two", "three", "four", "five"])
    {
        let web = node.resume("/src/web", session).await;
        assert_eq!(web, "web", "before {what}");
        let mut asked = None;
        if what == "mail" {
            asked = Some(node.handed("web").await.1);
        } else {
            let question = question("web");
            let id = question.message().id;
            node.store.queue(&[question], DAY).await.unwrap();
            // One that arrived ends there.
            if !["sent", "expired"].contains(&what) {
                node.store.accepted(&other(), id).await.unwrap();
            }
            asked.replace(id);
            if what == "refused" {
                node.ended(id, End::Refused).await;
                assert!(!node.closes("web").await, "it has not heard so");
                assert_eq!(node.notices("web").await, 1);
            }
        }
        if what == "expired" {
            node.wait(DAY).await;
            assert_eq!(node.notices("web").await, 1);
        }
        let id = asked.unwrap();
        assert!(!node.ends("web").await, "{what}");
        assert_eq!(node.names().await, ["web"], "{what}");
        assert_eq!(node.resume("/src/web", session).await, "web", "{what}");
        match what {
            "sent" | "open" => {
                node.store.accepted(&other(), id).await.unwrap();
                node.ended(id, End::Acked).await;
            }
            _ => {
                let acked = match what {
                    "mail" => node.store.ack(&name("web"), &other(), id).await,
                    _ => node.store.told(&name("web"), id).await,
                };
                let acked = acked.unwrap();
                assert_eq!(acked, Acked::Now, "{what}");
            }
        }
        assert!(node.ends("web").await, "{what} is over");
    }
}

/// Another session has its name, and keeps it.
#[tokio::test]
async fn a_closed_mailbox_opens_under_another_name_if_its_own_is_taken() {
    let mut node = Node::new().await;
    node.resume("/src/web", "one").await;
    assert!(node.ends("web").await);
    assert_eq!(node.resume("/src/web", "two").await, "web");
    let (one, two) = ("one", "two");
    assert_eq!(node.resume("/src/web", one).await, "web-2");
    assert_eq!(
        node.of_conversation(Path::new("/src/web"), two).await,
        "web"
    );
    assert_eq!(
        node.of_conversation(Path::new("/src/web"), one).await,
        "web-2"
    );
    // The same when it goes on with that conversation in an open window. The new mailbox that it leaves there goes
    // away, so the name of that is free.
    assert!(node.ends("web-2").await);
    assert_eq!(node.resume("/src/web", "three").await, "web-2");
    let went = node.goes_on("web-2", one, &["web"]).await;
    assert_eq!(went.as_deref(), Some("web-2"));
    assert_eq!(
        node.of_conversation(Path::new("/src/web"), two).await,
        "web"
    );
}

/// `claude --continue`: its server says another conversation before the hook names the right one, and gets a new
/// mailbox with the name of the closed one. That one takes it back, with all that came in between.
#[tokio::test]
async fn a_session_that_goes_on_gets_its_name_back_from_the_new_mailbox_that_it_leaves() {
    for is_used in [false, true] {
        let mut node = Node::new().await;
        let web = name("web");
        node.resume("/src/web", "one").await;
        let its = node.store.leads_to(&web).await.unwrap();
        assert!(node.ends("web").await);
        assert_eq!(node.resume("/src/web", "wrong").await, "web");
        let mut expected = Vec::new();
        if is_used {
            expected.push(node.handed("web").await.1);
            node.asks("web").await;
        }
        let went = node.store.goes_on(&web, "one", &[], "ended", false).await;
        assert_eq!(went.unwrap(), Some(web.clone()), "used: {is_used}");
        assert_eq!(node.names().await, ["web"]);
        assert_eq!(node.store.leads_to(&web).await.unwrap(), its);
        assert!(
            !node.store.named_anew(&web).await.unwrap().is_some(),
            "the same"
        );
        assert_eq!(node.waiting("web").await, expected);
        let steps = node.store.history().await.unwrap();
        assert!(steps.iter().all(|it| it.kind != "renamed"), "{steps:?}");
        let loads = node.store.mailboxes().await.unwrap();
        assert_eq!(loads, [(web, true)]);
    }
}

/// Somebody may come back for the one that it leaves, so that keeps its name.
#[tokio::test]
async fn a_session_that_goes_on_leaves_the_name_to_a_mailbox_that_a_hook_has_named() {
    let mut node = Node::new().await;
    let web = name("web");
    node.resume("/src/web", "one").await;
    assert!(node.ends("web").await);
    assert_eq!(node.resume("/src/web", "two").await, "web");
    node.store.confirms(&web, "two").await.unwrap();
    let went = node.goes_on("web", "one", &[]).await;
    assert_eq!(went.as_deref(), Some("web-2"));
    assert_eq!(node.names().await, ["web", "web-2"]);
    node.leave("web-2").await;
    assert_eq!(node.resume("/src/web", "two").await, "web");
}

/// Only its session does: a late answer does not make it look as if that had been there.
#[tokio::test]
async fn an_answer_does_not_change_when_the_session_was_there_last() {
    let mut node = Node::new().await;
    node.resume("/src/web", "one").await;
    let question = node.asks("web").await;
    assert!(node.ends("web").await);
    let web = name("web");
    let ended = node.store.closed_for(&web).await.unwrap().unwrap();
    node.wait(DAY).await;
    node.answered(2, "web", question).await.unwrap();
    let answer = node.waiting("web").await[0];
    node.store.ack(&web, &other(), answer).await.unwrap();
    assert!(node.closes("web").await);
    let since = node.store.closed_for(&web).await.unwrap().unwrap();
    assert_eq!(since, ended + DAY);
    assert_eq!(node.resume("/src/web", "one").await, "web");
    assert!(node.ends("web").await);
    let since = node.store.closed_for(&web).await.unwrap().unwrap();
    assert_eq!(since, Duration::ZERO);
}

/// An idle session that somebody stopped has nothing left, but whoever wrote to it before may do so again. The name
/// leads there as long as an old name would. A session that has it now comes first.
#[tokio::test]
async fn a_message_opens_a_mailbox_that_closed_in_the_last_7_days() {
    let mut node = Node::new().await;
    let web = name("web");
    for (days, gets_it) in [(0, true), (6, true), (8, false)] {
        assert_eq!(node.resume("/src/web", "one").await, "web");
        assert!(node.ends("web").await, "after {days} days");
        node.wait(DAY * days).await;
        let leads = node.store.goes_to(&web, &other(), None).await.unwrap();
        assert_eq!(leads.is_some(), gets_it, "after {days} days");
        assert!(node.names().await.is_empty(), "to look opens nothing");
        let (received, id) = node.handed("web").await;
        if gets_it {
            assert_eq!(node.waiting("web").await, [id]);
            assert_eq!(node.resume("/src/web", "one").await, "web");
            let acked = node.store.ack(&web, &other(), id).await.unwrap();
            assert_eq!(acked, Acked::Now);
            node.leave("web").await;
        } else {
            assert_eq!(received, UNKNOWN);
            assert!(node.names().await.is_empty());
        }
    }
    // Two closed with this name: the last one gets it.
    assert_eq!(node.resume("/src/web", "one").await, "web");
    assert!(node.ends("web").await);
    node.wait(DAY).await;
    assert_eq!(node.resume("/src/web", "two").await, "web");
    assert!(node.ends("web").await);
    let (_, id) = node.handed("web").await;
    assert_eq!(node.resume("/src/web", "two").await, "web");
    assert_eq!(node.waiting("web").await, [id]);
    assert_eq!(node.resume("/src/web", "one").await, "web-2");
}

/// The new name leads there, so the old one does too, for the 7 days that it had. It keeps nobody from taking it.
#[tokio::test]
async fn an_old_name_leads_on_to_a_closed_mailbox_unless_somebody_takes_it() {
    let (web, front) = (name("web"), name("front"));
    for (days, taken, gets_it) in [(3, false, true), (5, false, false), (3, true, false)] {
        let case = (days, taken);
        let mut node = Node::new().await;
        node.resume("/src/web", "one").await;
        assert_eq!(node.rename("web", "front").await, Renamed::Done);
        let its = node.store.leads_to(&front).await.unwrap();
        node.wait(DAY * 3).await;
        assert!(node.ends("front").await);
        // Nobody has swept yet.
        *node.time.lock().unwrap() += DAY * days;
        let leads = node.store.goes_to(&web, &other(), None).await.unwrap();
        assert_eq!(leads.is_some(), gets_it || taken, "{case:?}");
        node.store.sweep().await.unwrap();
        assert_eq!(node.store.leads_to(&web).await.unwrap(), None, "{case:?}");
        if taken {
            assert_eq!(node.resume("/src/web", "two").await, "web");
            assert!(node.ends("web").await);
            // Theirs is closed too, and still the name is not that of the first one.
            let leads = node.store.goes_to(&web, &other(), None).await.unwrap();
            assert!(leads.is_some() && leads != its, "{case:?}");
        }
        let (_, id) = node.handed("web").await;
        let front = node.resume("/src/web", "one").await;
        assert_eq!(front, "front", "{case:?}");
        let expected = if gets_it { vec![id] } else { vec![] };
        assert_eq!(node.waiting("front").await, expected, "{case:?}");
    }
}

/// Whoever has a name last gets the mail for it, whether or not those who had it are closed.
#[tokio::test]
async fn an_old_name_leads_to_whoever_had_it_last() {
    let web = name("web");
    // The first one gave the name up, and is back when the second one closes.
    let mut node = Node::new().await;
    node.resume("/src/web", "one").await;
    assert_eq!(node.rename("web", "front").await, Renamed::Done);
    assert!(node.ends("front").await);
    node.wait(DAY).await;
    assert_eq!(node.resume("/src/web", "two").await, "web");
    let second = node.store.leads_to(&web).await.unwrap();
    assert_eq!(node.resume("/src/web", "one").await, "front");
    assert!(node.ends("web").await);
    let leads = node.store.goes_to(&web, &other(), None).await.unwrap();
    assert_eq!(leads, second);
    let (_, id) = node.handed("web").await;
    assert!(node.waiting("front").await.is_empty());
    assert_eq!(node.resume("/src/web", "two").await, "web");
    assert_eq!(node.waiting("web").await, [id]);

    // The second one gave it up, and both are closed.
    let mut node = Node::new().await;
    node.resume("/src/web", "one").await;
    assert!(node.ends("web").await);
    node.wait(DAY).await;
    assert_eq!(node.resume("/src/web", "two").await, "web");
    let second = node.store.leads_to(&web).await.unwrap();
    assert_eq!(node.rename("web", "front").await, Renamed::Done);
    for closes in [false, true] {
        assert!(!closes || node.ends("front").await);
        let leads = node.store.goes_to(&web, &other(), None).await.unwrap();
        assert_eq!(leads, second, "closed: {closes}");
    }
}

/// A closed one that opens with a name has it last too.
#[tokio::test]
async fn a_name_that_a_closed_mailbox_opens_with_leads_nowhere_else_afterwards() {
    let mut node = Node::new().await;
    node.resume("/src/web", "one").await;
    let first = node.store.leads_to(&name("web")).await.unwrap();
    assert!(node.ends("web").await);
    assert_eq!(node.resume("/src/web", "two").await, "web");
    assert_eq!(node.rename("web", "front").await, Renamed::Done);
    assert!(node.ends("front").await);
    assert_eq!(node.resume("/src/web", "one").await, "web");
    assert_eq!(node.resume("/src/web", "two").await, "front");
    node.wait(DAY).await;
    assert!(node.ends("web").await);
    let leads = node.store.goes_to(&name("web"), &other(), None).await;
    assert_eq!(leads.unwrap(), first);
}

/// Mail does not make it younger, or a name that somebody writes to each day would never be over.
#[tokio::test]
async fn the_7_days_begin_when_the_session_was_there_last() {
    let mut node = Node::new().await;
    let web = name("web");
    node.resume("/src/web", "one").await;
    assert!(node.ends("web").await);
    node.wait(DAY * 6).await;
    let (_, id) = node.handed("web").await;
    node.store.ack(&web, &other(), id).await.unwrap();
    assert!(node.closes("web").await);
    node.wait(DAY * 2).await;
    assert_eq!(node.handed("web").await.0, UNKNOWN);
}

/// It knows itself under the old name. The mailbox may close once more before it comes back.
#[tokio::test]
async fn a_session_hears_once_that_its_mailbox_opened_under_another_name() {
    let mut node = Node::new().await;
    node.resume("/src/web", "one").await;
    let question = node.asks("web").await;
    assert!(node.ends("web").await);
    assert_eq!(node.resume("/src/web", "one").await, "web");
    let web = name("web");
    assert!(
        !node.store.named_anew(&web).await.unwrap().is_some(),
        "the same"
    );
    assert!(node.ends("web").await);
    node.resume("/src/web", "two").await;
    let to = node.answered(2, "web", question).await;
    assert_eq!(to.as_deref(), Some("web-2"));
    let web_2 = name("web-2");
    let answer = node.waiting("web-2").await[0];
    node.store.ack(&web_2, &other(), answer).await.unwrap();
    assert!(node.closes("web-2").await);
    assert_eq!(node.resume("/src/web", "one").await, "web-2");
    assert!(node.store.named_anew(&web_2).await.unwrap().is_some());
    assert!(
        !node.store.named_anew(&web_2).await.unwrap().is_some(),
        "once"
    );
}

/// Whoever chose the name, or was told it in an answer, has nothing to hear.
#[tokio::test]
async fn a_session_that_took_a_name_itself_does_not_hear_it() {
    for takes_over in [true, false] {
        let mut node = Node::new().await;
        node.resume("/src/web", "one").await;
        let question = node.asks("web").await;
        assert!(node.ends("web").await);
        node.resume("/src/web", "two").await;
        let to = node.answered(2, "web", question).await;
        assert_eq!(to.as_deref(), Some("web-2"));
        let now = if takes_over {
            node.resume("/src/web", "three").await;
            assert_eq!(node.take_over("web-3", "web-2").await, Renamed::Done);
            "web-2"
        } else {
            assert_eq!(node.resume("/src/web", "one").await, "web-2");
            assert_eq!(node.rename("web-2", "front").await, Renamed::Done);
            "front"
        };
        assert!(!node.store.named_anew(&name(now)).await.unwrap().is_some());
    }
}

/// A chosen name, one after a title, and what was said to it, are all its own.
#[tokio::test]
async fn a_mailbox_that_opens_again_has_all_that_it_had() {
    let mut node = Node::new().await;
    node.resume("/src/web", "one").await;
    assert_eq!(node.rename("web", "front").await, Renamed::Done);
    assert!(node.ends("front").await);
    assert_eq!(node.enter("/src/web").await, "web", "it left no old name");
    assert_eq!(node.resume("/src/web", "one").await, "front");
    let titled = node.entitle("front", "A title").await;
    assert_eq!(titled, None, "it has chosen its name");

    node.resume("/src/web", "two").await;
    let titled = node.entitle("web-2", "Login").await;
    assert_eq!(titled.as_deref(), Some("login"));
    assert!(node.ends("login").await);
    assert_eq!(node.resume("/src/web", "two").await, "login");
    let titled = node.entitle("login", "Logout").await;
    assert_eq!(titled.as_deref(), Some("logout"), "it follows the title");
    // Under another name it does not have the one of its title.
    assert!(node.ends("logout").await);
    assert_eq!(node.rename("front", "logout").await, Renamed::Done);
    assert_eq!(node.resume("/src/web", "two").await, "web-2");
    let titled = node.entitle("web-2", "Logout").await;
    assert_eq!(titled.as_deref(), Some("logout-2"));
}

#[tokio::test]
async fn a_late_answer_opens_the_closed_mailbox_that_asked() {
    let mut node = Node::new().await;
    node.resume("/src/web", "one").await;
    let question = node.asks("web").await;
    assert!(node.ends("web").await);
    let to = node.answered(2, "web", question).await;
    assert_eq!(to.as_deref(), Some("web"));
    assert!(!node.closes("web").await, "the answer waits in it");
    assert_eq!(node.resume("/src/web", "one").await, "web");
    assert_eq!(node.waiting("web").await.len(), 1);
}

/// It goes to the mailbox and not to the name. The new owner of the name never sees it.
#[tokio::test]
async fn a_late_answer_never_goes_to_who_has_the_name_of_the_closed_mailbox_now() {
    let mut node = Node::new().await;
    node.resume("/src/web", "one").await;
    let question = node.asks("web").await;
    assert!(node.ends("web").await);
    assert_eq!(node.resume("/src/web", "two").await, "web");
    let to = node.answered(2, "web", question).await;
    assert_eq!(to.as_deref(), Some("web-2"));
    assert!(node.waiting("web").await.is_empty());
    assert_eq!(node.resume("/src/web", "one").await, "web-2");
    assert_eq!(node.waiting("web-2").await.len(), 1);
}

/// To look where it would go opens nothing, and neither does one that is refused.
#[tokio::test]
async fn only_an_answer_that_is_taken_opens_a_closed_mailbox() {
    let mut node = Node::new().await;
    node.resume("/src/web", "one").await;
    let question = node.asks("web").await;
    assert!(node.ends("web").await);
    let by = other();
    let to = node.store.goes_to(&name("web"), &by, Some(question)).await;
    assert!(to.unwrap().is_some());
    assert!(node.names().await.is_empty());
    let long = key(2).sign(Draft {
        text: Text::from("x".repeat(LIMITS.message_bytes + 1).as_str()),
        ..draft("api", "web", Some(question))
    });
    let refused = node.store.handed(&long, DAY, &LIMITS).await.unwrap();
    assert!(matches!(refused, Received::Refused(_)), "{refused:?}");
    assert!(node.names().await.is_empty());
}

/// It stays in what it has, so what it does not get must stay closed: nobody would be in there.
#[tokio::test]
async fn a_session_that_gets_another_mailbox_opens_none() {
    let mut node = Node::new().await;
    node.resume("/src/web", "one").await;
    assert!(node.ends("web").await);
    let web = node.comes("/src/web", Some("two"), Some("window"), &[]);
    assert_eq!(web.await, "web");
    node.leave("web").await;
    let comer = Comer {
        conversation: Some("one"),
        own: &[name("web")],
        is_lost: true,
        ..Comer::default()
    };
    let entered = node.store.enter_as(Path::new("/src/web"), &comer).await;
    assert_eq!(entered.unwrap(), name("web"));
    assert_eq!(node.names().await, ["web"]);
}

/// If a session that runs was ever taken for one that has ended, it still knows its name.
#[tokio::test]
async fn a_session_that_knows_its_name_gets_its_closed_mailbox_back() {
    let mut node = Node::new().await;
    node.enter("/src/web").await;
    assert_eq!(node.rename("web", "front").await, Renamed::Done);
    let number = node.store.leads_to(&name("front")).await.unwrap();
    assert!(node.ends("front").await);
    assert_eq!(node.store.last_as(&name("front")).await.unwrap(), number);
    assert_eq!(node.come_back("/src/web", "front").await, "front");
    assert_eq!(node.store.leads_to(&name("front")).await.unwrap(), number);
}

#[tokio::test]
async fn a_closed_mailbox_opens_only_in_its_own_folder() {
    let mut node = Node::new().await;
    node.enter("/src/db").await;
    assert_eq!(node.rename("db", "front").await, Renamed::Done);
    assert!(node.ends("front").await);
    assert_eq!(node.come_back("/src/web", "front").await, "web");
    assert_eq!(node.enter("/src/web").await, "web-2");
    assert_eq!(node.come_back("/src/db", "front").await, "front");
}

/// Nothing tells two sessions of such a program apart, so the next one goes on where the last one was.
#[tokio::test]
async fn a_program_without_conversations_gets_its_last_closed_mailbox() {
    let mut node = Node::new().await;
    node.resume("/src/web", "one").await;
    assert_eq!(node.enter("/src/web").await, "web-2");
    let question = node.asks("web-2").await;
    assert!(node.ends("web-2").await);
    assert!(node.ends("web").await);
    let agent = agent("codex");
    let codex = Comer {
        agent: Some(&agent),
        ..Comer::default()
    };
    let codex = node.store.enter_as(Path::new("/src/web"), &codex).await;
    assert_eq!(codex.unwrap(), name("web"), "another program");
    assert_eq!(node.enter("/src/web").await, "web-2");
    assert!(node.names().await.contains(&"web-2".to_owned()));
    let to = node.answered(2, "web-2", question).await;
    assert_eq!(to.as_deref(), Some("web-2"));
    // One with a chosen name says whose it is.
    assert_eq!(node.rename("web-2", "mine").await, Renamed::Done);
    assert!(!node.ends("mine").await);
    let waiting = node.waiting("mine").await;
    for id in waiting {
        let acked = node.store.ack(&name("mine"), &other(), id).await;
        assert_eq!(acked.unwrap(), Acked::Now);
    }
    assert!(node.closes("mine").await);
    assert_eq!(node.enter("/src/web").await, "web-2", "a new one");
    let to = node.answered(2, "web-2", question).await;
    assert_eq!(to.as_deref(), Some("mine"));
}

#[tokio::test]
async fn d17_a_closed_mailbox_goes_after_30_days_too() {
    let mut node = Node::new().await;
    node.resume("/src/web", "one").await;
    let number = node.store.leads_to(&name("web")).await.unwrap();
    let question = node.asks("web").await;
    assert!(node.ends("web").await);
    node.wait(DAY * 30 - MOMENT).await;
    let its = node.store.mailbox_of(Path::new("/src/web"), "one").await;
    assert_eq!(its.unwrap(), number);
    node.wait(MOMENT).await;
    let its = node.store.mailbox_of(Path::new("/src/web"), "one").await;
    assert_eq!(its.unwrap(), None);
    assert_eq!(node.answered(2, "web", question).await, None);
    assert_eq!(node.store.last_as(&name("web")).await.unwrap(), None);
}

/// The clock was ahead when it closed. It must not stay for longer because of that.
#[tokio::test]
async fn a_closed_mailbox_from_the_future_goes_after_30_days() {
    let mut node = Node::new().await;
    node.resume("/src/web", "one").await;
    *node.time.lock().unwrap() += DAY * 300;
    assert!(node.ends("web").await);
    *node.time.lock().unwrap() -= DAY * 300;
    node.wait(Duration::ZERO).await;
    node.wait(DAY * 30).await;
    let its = node.store.mailbox_of(Path::new("/src/web"), "one").await;
    assert_eq!(its.unwrap(), None);
}
