mod common;

use common::Handed;
use std::path::{Path, PathBuf};
use std::slice::from_ref;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use bark_proto::{
    AgentName, Draft, End, Load, MachineKey, MessageId, NAME_MAX, Refusal, SessionName, SigningKey,
    Text, Verified,
};
use bark_store::{Acked, Limits, Part, Receipt, Received, Renamed, Store, StoreKey, title_name};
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

    /// As the node does it for a session that says which conversation it goes on with.
    async fn resume(&mut self, folder: &str, conversation: &str) -> String {
        let before = self
            .store
            .mailbox_of(Path::new(folder), conversation)
            .await
            .unwrap();
        let entered = self.store.enter(Path::new(folder), before.as_ref()).await;
        let name = entered.unwrap();
        self.store.remember(&name, conversation).await.unwrap();
        name.to_string()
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
        let named = self.store.entitle(&name(own), title).await.unwrap();
        named.map(|name| name.to_string())
    }

    async fn leads_to(&self, one: &str, other: &str) -> bool {
        let [one, other] = [one, other].map(name);
        let one = self.store.leads_to(&one).await.unwrap();
        one.is_some() && one == self.store.leads_to(&other).await.unwrap()
    }

    async fn take_over(&mut self, from: &str, to: &str) -> Renamed {
        let taken = self.store.take_over(&name(from), &name(to)).await;
        taken.unwrap()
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

fn other() -> MachineKey {
    SigningKey::from_bytes(&[2; 32]).machine_key()
}

fn message(to: &str) -> Verified {
    message_from("api", to)
}

fn message_from(from: &str, to: &str) -> Verified {
    SigningKey::from_bytes(&[2; 32]).sign(Draft {
        id: MessageId::random(),
        from: name(from),
        to: name(to),
        to_machine: SigningKey::from_bytes(&[1; 32]).machine_key(),
        in_reply_to: None,
        depth: 0,
        broadcast: None,
        no_hurry: false,
        sent_at_ms: 0,
        content_type: None,
        text: Text::from("hello"),
    })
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

/// Mail on its way to the old name would reach the wrong session.
#[tokio::test]
async fn a_name_that_is_used_or_forwards_is_taken() {
    let mut node = Node::new().await;
    node.enter("/src/a").await;
    node.enter("/src/b").await;
    assert_eq!(node.rename("a", "c").await, Renamed::Done);
    for taken in ["c", "a"] {
        assert_eq!(node.rename("b", taken).await, Renamed::Taken, "{taken}");
    }
    assert_eq!(node.enter("/other/a").await, "a-2");
    assert_eq!(node.rename("never-seen", "d").await, Renamed::Unknown);
    assert_eq!(node.rename("b", "b").await, Renamed::Done);
    assert_eq!(node.handed("b").await.0, Received::Accepted);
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

/// That a session is there is noted once an hour, so a node that was killed may know it an hour less exactly.
#[tokio::test]
async fn d17_a_mailbox_counts_from_at_most_an_hour_before_the_node_was_killed() {
    let mut node = Node::new().await;
    node.enter("/src/web").await;
    for _ in 0..3 {
        node.wait(HOUR * 25 - MOMENT).await;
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

/// The reader would take the message for one of the new session, and answer to that.
#[tokio::test]
async fn a_name_is_not_given_again_while_a_message_from_it_waits() {
    let mut node = Node::new().await;
    for folder in ["/src/api", "/src/web"] {
        node.enter(folder).await;
    }
    let sent = message("web");
    let to = sent.message().to_machine;
    let queued = node.store.queue(from_ref(&sent), DAY * 30).await;
    queued.unwrap();
    assert_eq!(node.rename("api", "ops").await, Renamed::Done);
    node.wait(DAY * 8).await;
    assert_eq!(node.handed("api").await.0, UNKNOWN, "it forwards no more");
    assert_eq!(node.rename("web", "api").await, Renamed::Taken);
    assert_eq!(node.enter("/other/api").await, "api-2");
    assert_eq!(node.rename("ops", "api").await, Renamed::Done, "its own");
    assert_eq!(node.rename("api", "ops").await, Renamed::Done);
    node.wait(DAY * 8).await;

    let id = sent.message().id;
    let end = End::Acked;
    let receipt = Receipt { id, end };
    node.store.ended(&to, receipt).await.unwrap();
    assert_eq!(node.rename("web", "api").await, Renamed::Done);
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

#[tokio::test]
async fn an_unknown_conversation_takes_the_oldest_free_mailbox_with_a_default_name() {
    let mut node = Node::new().await;
    node.resume("/src/web", "one").await;
    node.resume("/src/web", "two").await;
    node = node.reopen().await;
    assert_eq!(node.resume("/src/web", "new").await, "web");
    assert_eq!(node.resume("/src/web", "one").await, "web-2", "not in use");
    assert_eq!(node.resume("/src/web", "two").await, "web-3", "both in use");
}

#[tokio::test]
async fn a_mailbox_in_use_is_not_given_away_and_stays_that_of_its_conversation() {
    let mut node = Node::new().await;
    assert_eq!(node.resume("/src/web", "one").await, "web");
    assert_eq!(
        node.resume("/src/web", "one").await,
        "web-2",
        "a second one"
    );
    node.leave("web").await;
    node.leave("web-2").await;
    assert_eq!(node.resume("/src/web", "other").await, "web");
    node.leave("web").await;
    assert_eq!(
        node.resume("/src/web", "one").await,
        "web",
        "the oldest free one"
    );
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
    let window = node
        .store
        .enter_one_of(folder, &[], &[], Some("window"), None);
    assert_eq!(window.await.unwrap(), web);
    let comes = node.store.comes("one", Some("background"), Some(&web));
    comes.await.unwrap();
    assert_eq!(
        node.store.mailboxes().await.unwrap(),
        [(web.clone(), false)]
    );
    node = node.reopen().await;
    assert!(node.store.has_come("one").await.unwrap());
    let its = node.store.mailbox_of(folder, "one").await.unwrap();
    assert_eq!(its, Some(web.clone()));
    let processes = node.store.processes().await.unwrap();
    assert_eq!(processes, [(web, "background".to_owned())]);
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
        ('web', X'2f7372632f776562', 0, 'one'), ('api', X'2f7372632f617069', 0, NULL)",
        older[older.len() - 1]
    );
    *older.last_mut().unwrap() = &filled;
    let store = Store::open_with(&path, &key, &older).await.unwrap();
    store.close().await.unwrap();
    let store = Store::open(&path, &key).await.unwrap();
    assert!(store.has_come("one").await.unwrap());
    assert!(!store.has_come("two").await.unwrap());
}

/// As after `/clear`, or when somebody resumes another conversation inside a session.
#[tokio::test]
async fn a_mailbox_follows_its_session_to_another_conversation() {
    let mut node = Node::new().await;
    node.resume("/src/web", "one").await;
    node.resume("/src/web", "two").await;
    let two = name("web-2");
    node.store.remember(&two, "cleared").await.unwrap();
    assert_eq!(
        node.store
            .mailbox_of(Path::new("/src/web"), "two")
            .await
            .unwrap(),
        None
    );
    node = node.reopen().await;
    assert_eq!(node.resume("/src/web", "cleared").await, "web-2");
    assert_eq!(node.resume("/src/web", "one").await, "web");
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

/// It came back under a name that it knew, and the other mailbox is free.
#[tokio::test]
async fn a_conversation_moves_to_the_mailbox_that_its_session_took() {
    let mut node = Node::new().await;
    node.resume("/src/web", "one").await;
    node.resume("/src/web", "two").await;
    node = node.reopen().await;
    assert_eq!(node.come_back("/src/web", "web").await, "web");
    node.store.remember(&name("web"), "two").await.unwrap();
    node = node.reopen().await;
    assert_eq!(node.resume("/src/web", "two").await, "web");
}

/// Claude Code may tell the MCP server another conversation at the start than its hooks a moment later.
#[tokio::test]
async fn a_chosen_mailbox_keeps_its_conversation_when_another_session_has_the_same() {
    let mut node = Node::new().await;
    node.resume("/src/web", "one").await;
    assert_eq!(node.rename("web", "front").await, Renamed::Done);
    node.leave("front").await;
    assert_eq!(node.resume("/src/web", "start").await, "web-2");
    let other = name("web-2");
    node.store.remember(&other, "one").await.unwrap();
    node.leave("web-2").await;
    assert_eq!(node.resume("/src/web", "one").await, "front");
}

#[tokio::test]
async fn whoever_had_a_mailbox_before_does_not_get_it_under_its_chosen_name() {
    let mut node = Node::new().await;
    node.resume("/src/web", "one").await;
    node.leave("web").await;
    assert_eq!(
        node.enter("/src/web").await,
        "web",
        "without a conversation"
    );
    assert_eq!(node.rename("web", "front").await, Renamed::Done);
    node.leave("front").await;
    assert_ne!(node.resume("/src/web", "one").await, "front");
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
async fn a_name_that_is_in_use_or_of_another_folder_is_not_taken_over() {
    let mut node = Node::new().await;
    node.enter("/src/web").await;
    node.enter("/src/web").await;
    node.enter("/src/db").await;
    assert_eq!(node.take_over("web-2", "web").await, Renamed::Taken);
    assert_eq!(node.take_over("web-2", "nobody").await, Renamed::Taken);
    node.leave("web").await;
    assert_eq!(node.take_over("db", "web").await, Renamed::Taken);
    assert_eq!(node.take_over("web-2", "web-2").await, Renamed::Taken);
    assert_eq!(node.take_over("web-2", "web").await, Renamed::Done);
    assert_eq!(node.take_over("web", "web").await, Renamed::Taken);
}

/// Which agent program each mailbox had last, by name.
async fn agents(node: &Node) -> Vec<(String, Option<String>)> {
    let key = SigningKey::from_bytes(&[1; 32]).machine_key();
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
    let entered = node
        .store
        .enter_one_of(folder, &[], &[], Some("1"), Some(&codex));
    assert_eq!(entered.await.unwrap(), web);
    // One that an older session entered, or a program that bark does not know.
    let other = node.store.enter_one_of(folder, &[], &[], Some("2"), None);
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
        let before = [&web];
        let entered = node
            .store
            .enter_one_of(folder, &before, &[], Some("3"), said)
            .await;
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
        let entered = node
            .store
            .enter_one_of(Path::new(folder), &[], &[], Some("1"), said);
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
    let closed = node
        .store
        .enter_one_of(folder, &[], &[], None, Some(&claude));
    assert_eq!(closed.await.unwrap(), name("web"));
    let own = node
        .store
        .enter_one_of(folder, &[], &[], None, Some(&codex));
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
    let key = StoreKey::from_bytes(&[7; 32]);
    // The nine steps that 0.2.0 had, and a mailbox as it wrote one.
    let mut older = Store::migrations()[..9].to_vec();
    let filled = format!(
        "{}; INSERT INTO mailboxes (name, folder, used_at) VALUES ('web', X'2f7372632f776562', 0)",
        older[8]
    );
    older[8] = &filled;
    Store::open_with(&path, &key, &older)
        .await
        .unwrap()
        .close()
        .await
        .unwrap();
    let mut store = Store::open(&path, &key).await.unwrap();
    let own = SigningKey::from_bytes(&[1; 32]).machine_key();
    let loads = store.unended(&own).await.unwrap().mailboxes;
    assert_eq!(loads.len(), 1);
    assert_eq!((loads[0].name.as_str(), &loads[0].agent), ("web", &None));
    let web = name("web");
    let codex = agent("codex");
    let before = [&web];
    let entered = store
        .enter_one_of(Path::new("/src/web"), &before, &[], None, Some(&codex))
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
    let entered = node
        .store
        .enter_one_of(folder, &[], &[], Some("1"), None)
        .await;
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
        let entered = node
            .store
            .enter_one_of(folder, &[&front], &[], process, None)
            .await;
        assert_eq!(entered.unwrap(), name("front"));
        let its = node.store.process_of(&web).await.unwrap();
        assert_eq!(its.as_deref(), process);
    }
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
    let other = node
        .store
        .enter_one_of(folder, &[&web], &held, None, None)
        .await;
    assert_eq!(other.unwrap(), name("web-2"));
    let own = node
        .store
        .enter_one_of(folder, &[&web], &[], None, None)
        .await;
    assert_eq!(own.unwrap(), web);
}
