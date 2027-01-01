//! What a sweep does is saved, each kind of it also alone. It asks the database whether anything changed, and undoes
//! everything otherwise: what was not counted would be undone each time, and nobody would hear of it.

mod common;

use common::Handed;
use std::fs;
use std::path::{Path, PathBuf};
use std::slice::from_ref;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use bark_proto::{Draft, MessageId, SigningKey, Text, Verified};
use bark_store::{Acked, Limits, Received, Renamed, Sent, Store, StoreKey};
use tempfile::TempDir;

const LIMITS: Limits = Limits {
    message_bytes: 100,
    mailbox_messages: 2,
};
const HOUR: Duration = Duration::from_secs(60 * 60);
const DAY: Duration = Duration::from_secs(24 * 60 * 60);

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

    fn passes(&self, time: Duration) {
        *self.time.lock().unwrap() += time;
    }

    /// Whether a sweep changes the database, right after this one was opened.
    async fn sweep_writes(self) -> (Self, bool) {
        let Self {
            store,
            time,
            path,
            _folder,
        } = self;
        drop(store);
        let mut store = open(&path, &time).await;
        let before = fs::read(&path).unwrap();
        store.sweep().await.unwrap();
        let writes = fs::read(&path).unwrap() != before;
        let node = Self {
            store,
            time,
            path,
            _folder,
        };
        (node, writes)
    }
}

async fn open(path: &Path, time: &Arc<Mutex<SystemTime>>) -> Store {
    let time = time.clone();
    let store = Store::open(path, &StoreKey::from_bytes(&[7; 32])).await;
    store.unwrap().with_clock(move || *time.lock().unwrap())
}

/// From another machine to this one.
fn message() -> Verified {
    SigningKey::from_bytes(&[2; 32]).sign(Draft {
        id: MessageId::random(),
        from: "api".parse().unwrap(),
        from_id: None,
        to: "web".parse().unwrap(),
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
async fn each_thing_that_a_sweep_does_is_saved_also_when_it_is_the_only_one() {
    for what in [
        "nothing",
        "a time that is ahead",
        "a sent message that waited too long",
        "a received message that waited too long",
        "an invite that ran out",
        "an abandoned mailbox",
        "the history that is too old",
        "a message that nobody needs any more",
    ] {
        let mut node = Node::new().await;
        let message = message();
        let (id, by) = (message.message().id, message.message().from_machine);
        let web = "web".parse().unwrap();
        if what == "a time that is ahead" {
            node.passes(DAY);
        }
        if !what.starts_with("a sent") && !what.starts_with("the history") {
            node.store.enter(Path::new("/web"), None).await.unwrap();
            node.store.leave(&web).await.unwrap();
        }
        match what {
            "a time that is ahead" => *node.time.lock().unwrap() -= DAY,
            "a sent message that waited too long" => {
                node.store.queue(from_ref(&message), HOUR).await.unwrap();
                node.passes(HOUR);
            }
            "a received message that waited too long" => {
                let received = node.store.handed(&message, HOUR, &LIMITS).await;
                assert_eq!(received.unwrap(), Received::Accepted);
                node.passes(HOUR);
            }
            "an invite that ran out" => {
                let label = "laptop".parse().unwrap();
                node.store.invite(&label, &[3; 16]).await.unwrap();
                node.passes(HOUR);
            }
            "an abandoned mailbox" => node.passes(DAY * 30),
            "the history that is too old" => {
                // It ends later than it was queued, so only its first step is too old.
                node.store.queue(from_ref(&message), DAY).await.unwrap();
                node.passes(DAY);
                node.store.sweep().await.unwrap();
                node.passes(DAY * 29);
            }
            "a message that nobody needs any more" => {
                // The other machine hears only later how it ended, so it is still here when its history is gone.
                let received = node.store.handed(&message, DAY, &LIMITS).await;
                assert_eq!(received.unwrap(), Received::Accepted);
                assert_eq!(node.store.ack(&web, &by, id).await.unwrap(), Acked::Now);
                node.passes(DAY * 31);
                node.store.sweep().await.unwrap();
                node.store.confirmed(&by, id).await.unwrap();
            }
            _ => {}
        }
        let writes;
        (node, writes) = node.sweep_writes().await;
        assert_eq!(writes, what != "nothing", "{what}");
        let (_, again) = node.sweep_writes().await;
        assert!(!again, "{what}: it was not saved");
    }
}

#[tokio::test]
async fn after_a_sweep_that_changed_nothing_the_next_message_is_saved() {
    let node = Node::new().await;
    let (mut node, writes) = node.sweep_writes().await;
    assert!(!writes);
    node.store.sweep().await.unwrap();
    node.store.enter(Path::new("/web"), None).await.unwrap();
    let front = "front".parse().unwrap();
    let renamed = node.store.rename(&"web".parse().unwrap(), &front).await;
    assert_eq!(renamed.unwrap(), Renamed::Done);
    let message = message();
    node.store.queue(from_ref(&message), HOUR).await.unwrap();
    (node, _) = node.sweep_writes().await;
    let sent = node.store.sent(message.message().id).await.unwrap();
    assert_eq!(sent, Some(Sent::Queued));
    let mailboxes = node.store.mailboxes().await.unwrap();
    assert_eq!(mailboxes, [(front, false)]);
}
