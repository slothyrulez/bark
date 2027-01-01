mod common;

use common::Handed;
use std::path::{Path, PathBuf};
use std::slice::from_ref;
use std::time::{Duration, SystemTime};

use bark_proto::{
    Broadcast, DEPTH_MAX, Draft, EXPIRY_MAX, MachineKey, MessageId, SessionName, SigningKey,
    TEXT_MAX, Text, Verified,
};
use bark_store::{Acked, Limits, Part, Received, Sender, Store, StoreError, StoreKey, Unread};
use tempfile::TempDir;

const LIMITS: Limits = Limits {
    message_bytes: 100,
    mailbox_messages: 10,
};

async fn open(path: &Path) -> Store {
    Store::open(path, &StoreKey::from_bytes(&[7; 32]))
        .await
        .unwrap()
}

fn name(name: &str) -> SessionName {
    name.parse().unwrap()
}

fn key(machine: u8) -> MachineKey {
    SigningKey::from_bytes(&[machine; 32]).machine_key()
}

/// From `api` on machine 2 to `web` on machine 1, where the store is.
fn message(text: &str) -> Verified {
    SigningKey::from_bytes(&[2; 32]).sign(Draft {
        id: MessageId::random(),
        from: name("api"),
        from_id: None,
        to: name("web"),
        to_machine: key(1),
        in_reply_to: None,
        depth: 0,
        broadcast: None,
        no_hurry: false,
        sent_at_ms: 0,
        content_type: None,
        text: Text::from(text),
    })
}

fn reply(from: &str, to: MessageId, text: &str) -> Draft {
    Draft {
        id: MessageId::random(),
        from: name(from),
        from_id: None,
        to: name("api"),
        to_machine: key(2),
        in_reply_to: Some(to),
        depth: 0,
        broadcast: None,
        no_hurry: false,
        sent_at_ms: 0,
        content_type: None,
        text: Text::from(text),
    }
}

struct Mailbox {
    store: Store,
    path: PathBuf,
    _folder: TempDir,
}

impl Mailbox {
    /// With these messages in it.
    async fn with(texts: &[&str]) -> (Self, Vec<MessageId>) {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("bark.db");
        let mut mailbox = Self {
            store: open(&path).await,
            path,
            _folder: folder,
        };
        for folder in ["/web", "/db"] {
            mailbox.store.enter(Path::new(folder), None).await.unwrap();
        }
        let mut ids = Vec::new();
        for text in texts {
            ids.push(mailbox.handed(text).await);
        }
        (mailbox, ids)
    }

    async fn handed(&mut self, text: &str) -> MessageId {
        let message = message(text);
        self.store
            .handed(&message, EXPIRY_MAX, &LIMITS)
            .await
            .unwrap();
        message.message().id
    }

    /// One that is to wake nobody.
    async fn handed_quiet(&mut self, text: &str) {
        let quiet = SigningKey::from_bytes(&[2; 32]).sign(Draft {
            to: name("web"),
            to_machine: key(1),
            no_hurry: true,
            ..reply("api", MessageId::random(), text)
        });
        let received = self.store.handed(&quiet, EXPIRY_MAX, &LIMITS);
        assert_eq!(received.await.unwrap(), Received::Accepted);
    }

    /// As after a restart.
    async fn reopen(self) -> Self {
        let Self {
            store,
            path,
            _folder,
        } = self;
        drop(store);
        Self {
            store: open(&path).await,
            path,
            _folder,
        }
    }

    /// The texts, each with whether it was seen before.
    async fn list(&mut self) -> Vec<(String, bool)> {
        let waiting = self
            .store
            .mailbox(&name("web"), Part::ALL)
            .await
            .unwrap()
            .messages;
        waiting
            .iter()
            .map(|waiting| (waiting.message.text.as_str().to_owned(), waiting.seen))
            .collect()
    }

    /// Sends from this machine.
    async fn send(&mut self, draft: Draft) -> Result<Option<Acked>, StoreError> {
        let message = SigningKey::from_bytes(&[1; 32]).sign(draft);
        self.store.queue(from_ref(&message), EXPIRY_MAX).await
    }

    async fn ack(&mut self, by: &str, from: u8, id: MessageId) -> Acked {
        let (by, from) = (name(by), key(from));
        self.store.ack(&by, &from, id).await.unwrap()
    }

    async fn announce(&mut self) -> Vec<Sender> {
        self.store.announce(&name("web")).await.unwrap()
    }
}

fn listed(texts: &[(&str, bool)]) -> Vec<(String, bool)> {
    texts
        .iter()
        .map(|(text, seen)| ((*text).to_owned(), *seen))
        .collect()
}

#[tokio::test]
async fn d06_reading_never_consumes() {
    let (mut mailbox, ids) = Mailbox::with(&["one", "two"]).await;
    assert_eq!(
        mailbox.list().await,
        listed(&[("one", false), ("two", false)])
    );
    mailbox.handed("three").await;
    for _ in 0..3 {
        let list = mailbox.list().await;
        assert_eq!(list[..2], listed(&[("one", true), ("two", true)]));
        assert_eq!(list[2].0, "three");
        mailbox = mailbox.reopen().await;
    }
    assert_eq!(mailbox.ack("web", 2, ids[0]).await, Acked::Now);
    assert_eq!(
        mailbox.list().await,
        listed(&[("two", true), ("three", true)])
    );
}

/// The agent was not shown the other mailbox's messages.
#[tokio::test]
async fn d06_listing_one_mailbox_leaves_the_others_unseen() {
    let (mut mailbox, _) = Mailbox::with(&["one"]).await;
    assert_eq!(
        mailbox
            .store
            .mailbox(&name("db"), Part::ALL)
            .await
            .unwrap()
            .messages,
        []
    );
    assert_eq!(mailbox.list().await, listed(&[("one", false)]));
}

#[tokio::test]
async fn d06_a_reply_ends_the_message_it_answers() {
    let (mut mailbox, ids) = Mailbox::with(&["one", "two"]).await;
    // A session answers only what it has listed.
    mailbox.list().await;
    let reply = reply("web", ids[0], "done");
    let id = reply.id;
    assert_eq!(mailbox.send(reply).await.unwrap(), Some(Acked::Now));
    mailbox = mailbox.reopen().await;
    assert_eq!(mailbox.list().await, listed(&[("two", true)]));
    let queued = mailbox.store.queued(&key(2)).await.unwrap();
    assert_eq!(
        queued.iter().map(|queued| queued.id).collect::<Vec<_>>(),
        [id]
    );
}

#[tokio::test]
async fn a_reply_to_what_was_not_listed_ends_nothing() {
    let (mut mailbox, ids) = Mailbox::with(&["one"]).await;
    let reply = reply("web", ids[0], "done");
    assert_eq!(mailbox.send(reply).await.unwrap(), Some(Acked::Unknown));
    assert_eq!(mailbox.list().await, listed(&[("one", false)]));
}

#[tokio::test]
async fn a_message_that_answers_nothing_ends_nothing() {
    let (mut mailbox, _) = Mailbox::with(&["one"]).await;
    let acked = mailbox
        .store
        .queue(from_ref(&message("new")), EXPIRY_MAX)
        .await
        .unwrap();
    assert_eq!(acked, None);
    assert_eq!(mailbox.list().await, listed(&[("one", false)]));
}

/// The reply still goes out: what it answers may have expired, or may be in another session's hands.
#[tokio::test]
async fn a_reply_to_something_that_is_not_waiting_is_sent_and_reported() {
    let (mut mailbox, ids) = Mailbox::with(&["one"]).await;
    mailbox.list().await;
    for (from, to, acked) in [
        ("db", ids[0], Acked::Unknown),
        ("web", MessageId::random(), Acked::Unknown),
        ("web", ids[0], Acked::Now),
        ("web", ids[0], Acked::Before),
    ] {
        let reply = reply(from, to, "done");
        assert_eq!(mailbox.send(reply).await.unwrap(), Some(acked));
    }
    assert_eq!(mailbox.store.queued(&key(2)).await.unwrap().len(), 4);
}

#[tokio::test]
async fn d07_a_failed_reply_leaves_its_message_waiting() {
    let (mut mailbox, ids) = Mailbox::with(&["one"]).await;
    let long = reply("web", ids[0], &"x".repeat(TEXT_MAX + 1));
    let error = mailbox.send(long).await.unwrap_err();
    assert!(matches!(error, StoreError::TooLong), "{error}");
    assert_eq!(mailbox.list().await, listed(&[("one", false)]));

    // This one fails in the database, after the acknowledgement: its id is taken.
    let first = message("first");
    mailbox
        .store
        .queue(from_ref(&first), EXPIRY_MAX)
        .await
        .unwrap();
    let again = Draft {
        id: first.message().id,
        ..reply("web", ids[0], "done")
    };
    mailbox.send(again).await.unwrap_err();
    assert_eq!(mailbox.list().await, listed(&[("one", true)]));
}

#[tokio::test]
async fn d09_a_message_is_announced_once() {
    let api = Sender {
        machine: key(2),
        session: name("api"),
    };
    let (mut mailbox, _) = Mailbox::with(&["one", "two"]).await;
    assert_eq!(mailbox.announce().await, [api.clone(), api.clone()]);
    for _ in 0..2 {
        assert_eq!(mailbox.announce().await, []);
        mailbox = mailbox.reopen().await;
    }
    mailbox.handed("three").await;
    assert_eq!(mailbox.announce().await, [api], "only the new one");
}

#[tokio::test]
async fn d21_what_nobody_heard_is_announced_again() {
    let (mut mailbox, _) = Mailbox::with(&["seen"]).await;
    mailbox.list().await;
    let ended = mailbox.handed("ended").await;
    mailbox.ack("web", 2, ended).await;
    mailbox.handed("new").await;
    assert_eq!(mailbox.announce().await.len(), 1);
    mailbox.store.unheard(&name("db")).await.unwrap();
    assert_eq!(mailbox.announce().await, [], "of another mailbox");
    mailbox.store.unheard(&name("web")).await.unwrap();
    assert_eq!(mailbox.announce().await.len(), 1);
    assert_eq!(mailbox.announce().await, []);
}

/// As long as nobody has heard it, the store does not say that anybody was told. Then only what was told counts, and
/// not what came meanwhile.
#[tokio::test]
async fn what_somebody_is_being_told_counts_once_they_have_heard() {
    let api = Sender {
        machine: key(2),
        session: name("api"),
    };
    let web = name("web");
    let (mut mailbox, _) = Mailbox::with(&["one", "two"]).await;
    let two = [api.clone(), api.clone()];
    assert_eq!(mailbox.store.news(&web).await.unwrap().0, two);
    mailbox = mailbox.reopen().await;
    let (from, told) = mailbox.store.news(&web).await.unwrap();
    assert_eq!(from, two);
    let three = mailbox.handed("three").await;
    for _ in 0..2 {
        mailbox.store.heard(&told).await.unwrap();
        mailbox = mailbox.reopen().await;
        let (from, _) = mailbox.store.news(&web).await.unwrap();
        assert_eq!(from, std::slice::from_ref(&api), "the third");
    }
    // Heard twice, they still wake when it turns out that nobody was there.
    mailbox.ack("web", 2, three).await;
    mailbox.store.unheard(&web).await.unwrap();
    assert_eq!(mailbox.announce().await.len(), 2);
    assert_eq!(mailbox.list().await.len(), 2);
    assert_eq!(mailbox.announce().await, [], "what was listed");
}

/// By it one knows whether a later one has come that nobody was woken for.
#[tokio::test]
async fn the_newest_is_the_last_one_that_is_to_wake() {
    let web = name("web");
    let (mut mailbox, _) = Mailbox::with(&["one"]).await;
    let (_, told) = mailbox.store.news(&web).await.unwrap();
    let first = told.newest().unwrap();
    mailbox.handed_quiet("quiet").await;
    let (from, told) = mailbox.store.news(&web).await.unwrap();
    assert_eq!((from.len(), told.newest()), (2, Some(first)));
    let later = mailbox.handed("later").await;
    let (_, told) = mailbox.store.news(&web).await.unwrap();
    assert!(told.newest() > Some(first), "{told:?}");
    // It has ended, and the first is the newest again. Whatever comes then is later than both.
    let had = told.newest();
    mailbox.ack("web", 2, later).await;
    let (_, told) = mailbox.store.news(&web).await.unwrap();
    assert_eq!(told.newest(), Some(first));
    mailbox = mailbox.reopen().await;
    mailbox.handed("last").await;
    let (_, told) = mailbox.store.news(&web).await.unwrap();
    assert!(told.newest() > had, "{told:?}");
    mailbox.store.heard(&told).await.unwrap();
    let (_, told) = mailbox.store.news(&web).await.unwrap();
    assert_eq!(told.newest(), None);
}

/// Its time may run out before the session is idle. The text is gone then, and there is nothing to tell.
#[tokio::test]
async fn what_ran_out_of_time_is_told_to_nobody() {
    let (mailbox, _) = Mailbox::with(&["one"]).await;
    let later = SystemTime::now() + EXPIRY_MAX + Duration::from_secs(1);
    let mut store = mailbox.store.with_clock(move || later);
    assert_eq!(store.news(&name("web")).await.unwrap().0, []);
    assert!(store.ended_by_time(), "its sender waits to hear it");
}

/// A quiet one is told with one that wakes, and does not wake later either.
#[tokio::test]
async fn a_quiet_message_that_was_told_is_not_told_again() {
    let web = name("web");
    let (mut mailbox, _) = Mailbox::with(&[]).await;
    mailbox.handed_quiet("quiet").await;
    assert_eq!(mailbox.store.news(&web).await.unwrap().0, []);
    mailbox.handed("wakes").await;
    let (from, told) = mailbox.store.news(&web).await.unwrap();
    assert_eq!(from.len(), 2);
    mailbox.store.heard(&told).await.unwrap();
    assert_eq!(mailbox.announce().await, []);
    mailbox.handed("wakes again").await;
    assert_eq!(mailbox.announce().await.len(), 1);
    // And it is a quiet one still, when nobody heard of all that.
    mailbox.store.unheard(&web).await.unwrap();
    assert_eq!(mailbox.announce().await.len(), 3);
}

/// The wake-up may have been lost, so it does not count as seen.
#[tokio::test]
async fn d08_an_announced_message_is_still_unseen() {
    let (mut mailbox, _) = Mailbox::with(&["one"]).await;
    mailbox.announce().await;
    assert_eq!(mailbox.list().await, listed(&[("one", false)]));
    assert_eq!(mailbox.list().await, listed(&[("one", true)]));
}

#[tokio::test]
async fn d09_what_was_seen_or_ended_wakes_nobody() {
    let (mut mailbox, _) = Mailbox::with(&["seen"]).await;
    mailbox.list().await;
    let ended = mailbox.handed("ended").await;
    mailbox.ack("web", 2, ended).await;
    assert_eq!(mailbox.announce().await, []);
}

#[tokio::test]
async fn announcing_to_one_mailbox_leaves_the_others_alone() {
    let (mut mailbox, _) = Mailbox::with(&["one"]).await;
    assert_eq!(mailbox.store.announce(&name("db")).await.unwrap(), []);
    assert_eq!(mailbox.announce().await.len(), 1);
}

#[tokio::test]
async fn acknowledging_twice_or_for_another_mailbox_is_harmless_and_reported() {
    let (mut mailbox, ids) = Mailbox::with(&["one"]).await;
    assert_eq!(mailbox.ack("db", 2, ids[0]).await, Acked::Unknown);
    assert_eq!(mailbox.ack("web", 3, ids[0]).await, Acked::Unknown);
    assert_eq!(
        mailbox.ack("web", 2, MessageId::random()).await,
        Acked::Unknown
    );
    assert_eq!(mailbox.list().await.len(), 1);
    assert_eq!(mailbox.ack("web", 2, ids[0]).await, Acked::Now);
    assert_eq!(mailbox.ack("web", 2, ids[0]).await, Acked::Before);
    assert_eq!(mailbox.ack("db", 2, ids[0]).await, Acked::Unknown);
}

/// The texts of one part, and how many wait after it.
async fn part(mailbox: &mut Mailbox, part: Part) -> (Vec<String>, i64, usize) {
    let page = mailbox.store.mailbox(&name("web"), part).await.unwrap();
    let last = page.messages.last().map_or(0, |last| last.position);
    let texts = page
        .messages
        .iter()
        .map(|one| one.message.text.as_str().to_owned());
    (texts.collect(), last, page.more)
}

/// And a message of the first page may end meanwhile.
#[tokio::test]
async fn a_long_mailbox_is_listed_in_parts() {
    let (mut mailbox, ids) = Mailbox::with(&["1", "2", "3", "4", "5"]).await;
    let two = |after| Part {
        after,
        at_most: 2,
        ..Part::ALL
    };
    let (texts, last, more) = part(&mut mailbox, two(0)).await;
    assert_eq!((texts, more), (vec!["1".into(), "2".into()], 3));
    let seen = |page: Vec<(String, bool)>| page.into_iter().filter(|one| one.1).count();
    mailbox
        .store
        .ack(&name("web"), &key(2), ids[1])
        .await
        .unwrap();
    let (texts, last, more) = part(&mut mailbox, two(last)).await;
    assert_eq!((texts, more), (vec!["3".into(), "4".into()], 1));
    // Only what was listed counts as seen.
    assert_eq!(mailbox.store.announce(&name("web")).await.unwrap().len(), 1);
    let (texts, last, more) = part(&mut mailbox, two(last)).await;
    assert_eq!((texts, more), (vec!["5".into()], 0));
    assert_eq!(part(&mut mailbox, two(last)).await, (vec![], 0, 0));
    assert_eq!(seen(mailbox.list().await), 4);
}

#[tokio::test]
async fn a_part_holds_only_so_much_text_but_at_least_one_message() {
    let (mut mailbox, _) = Mailbox::with(&["aaaa", "bbbb", "c", "d"]).await;
    let bytes = |after, bytes| Part {
        after,
        bytes,
        ..Part::ALL
    };
    let (texts, last, more) = part(&mut mailbox, bytes(0, 3)).await;
    assert_eq!((texts, more), (vec!["aaaa".into()], 3));
    // `c` would fit, but `bbbb` before it does not.
    let (texts, _, more) = part(&mut mailbox, bytes(0, 7)).await;
    assert_eq!((texts, more), (vec!["aaaa".into()], 3));
    assert_eq!(
        mailbox.list().await[1],
        ("bbbb".into(), false),
        "not listed yet"
    );
    let (texts, _, more) = part(&mut mailbox, bytes(last, 5)).await;
    assert_eq!((texts, more), (vec!["bbbb".into(), "c".into()], 1));
}

#[tokio::test]
async fn an_id_finds_only_messages_that_were_listed_in_that_mailbox() {
    let (mut mailbox, ids) = Mailbox::with(&["one"]).await;
    let web = name("web");
    assert_eq!(mailbox.store.authors(&web, ids[0]).await.unwrap(), []);
    mailbox.list().await;
    assert_eq!(mailbox.store.authors(&web, ids[0]).await.unwrap(), [key(2)]);
    assert_eq!(
        mailbox.store.authors(&name("db"), ids[0]).await.unwrap(),
        []
    );
    assert_eq!(
        mailbox
            .store
            .authors(&web, MessageId::random())
            .await
            .unwrap(),
        []
    );
    mailbox.store.ack(&web, &key(2), ids[0]).await.unwrap();
    assert_eq!(
        mailbox.store.authors(&web, ids[0]).await.unwrap(),
        [key(2)],
        "ended"
    );
}

#[tokio::test]
async fn what_is_unread_is_counted_and_nothing_changes() {
    let (mut mailbox, ids) = Mailbox::with(&["one", "two", "three"]).await;
    let web = name("web");
    let one = Sender {
        machine: key(2),
        session: name("api"),
    };
    let left = async |mailbox: &Mailbox| {
        let unread = mailbox.store.unread(&web).await.unwrap();
        assert_eq!(unread.notices, 0);
        (unread.from, unread.listed)
    };
    for _ in 0..2 {
        assert_eq!(left(&mailbox).await, (vec![one.clone(); 3], 0));
    }
    assert_eq!(
        mailbox.store.unread(&name("db")).await.unwrap(),
        Unread::default()
    );
    // Announced is not read.
    assert_eq!(mailbox.store.announce(&web).await.unwrap().len(), 3);
    mailbox.store.ack(&web, &key(2), ids[2]).await.unwrap();
    assert_eq!(left(&mailbox).await, (vec![one.clone(); 2], 0));
    let first = Part {
        at_most: 1,
        ..Part::ALL
    };
    mailbox.store.mailbox(&web, first).await.unwrap();
    assert_eq!(left(&mailbox).await, (vec![one.clone()], 1));
    mailbox.store.ack(&web, &key(2), ids[0]).await.unwrap();
    assert_eq!(left(&mailbox).await, (vec![one], 0));
    mailbox.store.mailbox(&web, Part::ALL).await.unwrap();
    assert_eq!(left(&mailbox).await, (vec![], 1));
}

/// It arrives like any other, but the hook of a prompt has to mention it.
#[tokio::test]
async fn a_message_that_is_too_deep_is_unread_but_not_announced() {
    let (mut mailbox, _) = Mailbox::with(&[]).await;
    let web = name("web");
    for (depth, announced) in [(DEPTH_MAX, 1), (DEPTH_MAX + 1, 0), (u32::MAX, 0), (0, 1)] {
        let deep = Draft {
            from: name("api"),
            to: web.clone(),
            to_machine: key(1),
            depth,
            ..reply("api", MessageId::random(), "again")
        };
        let deep = SigningKey::from_bytes(&[2; 32]).sign(deep);
        let id = deep.message().id;
        let before = mailbox.store.unread(&web).await.unwrap().from.len();
        for _ in 0..2 {
            let received = mailbox.store.handed(&deep, EXPIRY_MAX, &LIMITS);
            assert_eq!(received.await.unwrap(), Received::Accepted);
        }
        mailbox = mailbox.reopen().await;
        let told = mailbox.store.announce(&web).await.unwrap();
        assert_eq!(told.len(), announced, "{depth}");
        let unread = mailbox.store.unread(&web).await.unwrap().from.len();
        assert_eq!(unread, before + 1, "{depth}");
        let known = async |mailbox: &Mailbox, of: &str, from| {
            let known = mailbox.store.depth(&name(of), &key(from), id).await;
            known.unwrap()
        };
        assert_eq!(known(&mailbox, "web", 2).await, Some(depth));
        assert_eq!(known(&mailbox, "db", 2).await, None, "of another mailbox");
        assert_eq!(known(&mailbox, "web", 3).await, None, "of another machine");
        mailbox.store.ack(&web, &key(2), id).await.unwrap();
        assert_eq!(known(&mailbox, "web", 2).await, Some(depth), "it has ended");
        let next = mailbox
            .handed("so that the next one is not the first")
            .await;
        assert_eq!(mailbox.store.announce(&web).await.unwrap().len(), 1);
        assert_eq!(known(&mailbox, "web", 2).await, Some(depth));
        assert_eq!(
            mailbox.store.depth(&web, &key(2), next).await.unwrap(),
            Some(0)
        );
    }
}

/// A quiet one waits until something else wakes the session. `inbox` then lists both, so both count.
#[tokio::test]
async fn what_wakes_nobody_is_counted_when_another_message_wakes() {
    for (depth, broadcast, no_hurry) in [
        (0, Some(Broadcast::Quiet), false),
        (DEPTH_MAX + 1, None, false),
        (0, None, true),
    ] {
        let (mut mailbox, _) = Mailbox::with(&[]).await;
        let quiet = [(); 2].map(|()| {
            SigningKey::from_bytes(&[2; 32]).sign(Draft {
                to: name("web"),
                to_machine: key(1),
                depth,
                broadcast,
                no_hurry,
                ..reply("api", MessageId::random(), "quiet")
            })
        });
        for quiet in &quiet {
            let received = mailbox.store.handed(quiet, EXPIRY_MAX, &LIMITS);
            assert_eq!(received.await.unwrap(), Received::Accepted);
        }
        assert_eq!(mailbox.announce().await, [], "it wakes nobody");
        mailbox = mailbox.reopen().await;
        mailbox.ack("web", 2, quiet[0].message().id).await;
        let wakes = mailbox.handed("wakes").await;
        assert_eq!(mailbox.announce().await.len(), 2, "one quiet one has ended");
        mailbox.store.unheard(&name("web")).await.unwrap();
        assert_eq!(mailbox.announce().await.len(), 2, "nobody heard it");
        mailbox.store.unheard(&name("web")).await.unwrap();
        mailbox.ack("web", 2, wakes).await;
        assert_eq!(mailbox.announce().await, [], "the quiet one is still quiet");
        mailbox.handed("wakes again").await;
        assert_eq!(mailbox.announce().await.len(), 2);
        assert_eq!(mailbox.announce().await, [], "only once");
        mailbox.handed("wakes too").await;
        assert_eq!(mailbox.announce().await.len(), 1, "it was counted before");
    }
}

#[tokio::test]
async fn a_quiet_message_that_was_listed_is_not_counted_again() {
    let (mut mailbox, _) = Mailbox::with(&[]).await;
    let quiet = SigningKey::from_bytes(&[2; 32]).sign(Draft {
        to: name("web"),
        to_machine: key(1),
        broadcast: Some(Broadcast::Quiet),
        ..reply("api", MessageId::random(), "to all")
    });
    let received = mailbox.store.handed(&quiet, EXPIRY_MAX, &LIMITS);
    assert_eq!(received.await.unwrap(), Received::Accepted);
    assert_eq!(mailbox.list().await, listed(&[("to all", false)]));
    mailbox.handed("wakes").await;
    assert_eq!(mailbox.announce().await.len(), 1);
}

/// Written by the first bark, which knew no depth.
#[tokio::test]
async fn a_database_from_before_there_was_a_depth_keeps_its_messages() {
    let signed = r#"{"id":"67e55044-10b1-426f-9247-bb680e5fe0c8","from":"api","from_machine":"8a88e3dd7409f195fd52db2d3cba5d72ca6709bf1d94121bf3748801b40f6f5c","to":"web","to_machine":"8139770ea87d175f56a35466c34c7ecccb8d8a91b4ee37a25df60f5b8fc9b394","in_reply_to":"f47ac10b-58cc-4372-a567-0e02b2c3d479","sent_at_ms":1766000000000,"content_type":"application/json","text":"{\"ok\": true}","signature":"65bda82aa281929173da794c7157d53372c1ed2b8796fc6ed44f339151c89e138df935798dd3f7d69656d53896e402ea7b4a056b36b21ca9c0315d5fee11ec06"}"#;
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("bark.db");
    let old = format!(
        "{}; INSERT INTO mailboxes (name, folder, used_at) VALUES ('web', '/web', 0);
        INSERT INTO inbox (from_machine, id, mailbox, state, expires_at, from_session, to_session,
            arrived_at, bytes, message)
        VALUES ('{}', '67e55044-10b1-426f-9247-bb680e5fe0c8', 1, 'waiting', {}, 'api', 'web', 0, 12,
            '{signed}')",
        Store::migrations()[0],
        key(1),
        i64::MAX,
    );
    let first = Store::open_with(&path, &StoreKey::from_bytes(&[7; 32]), &[&old]).await;
    drop(first.unwrap());
    let mut store = open(&path).await;
    let web = name("web");
    assert_eq!(store.announce(&web).await.unwrap().len(), 1);
    let listed = store.mailbox(&web, Part::ALL).await.unwrap().messages;
    let message = listed[0].message.clone();
    assert_eq!(message.depth, 0);
    let id = message.id;
    assert!(message.verify().is_ok());
    assert_eq!(store.depth(&web, &key(1), id).await.unwrap(), Some(0));
}
