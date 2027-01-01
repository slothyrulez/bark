//! How often the store waits for the disk. Each time may take seconds on a slow one, and the node answers nobody
//! meanwhile.

use std::fs;
use std::path::Path;
use std::slice::from_ref;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use bark_proto::{Draft, MessageId, SessionName, SigningKey, Text, Verified};
use bark_store::{Acked, Here, Limits, Part, Received, Sent, Store, StoreKey};
use bark_testkit::syncs::count;

const LIMITS: Limits = Limits {
    message_bytes: 100,
    mailbox_messages: 2,
};
const HOUR: Duration = Duration::from_secs(60 * 60);

fn key() -> SigningKey {
    SigningKey::from_bytes(&[1; 32])
}

fn here() -> Here {
    Here {
        machine: key().machine_key(),
        limits: LIMITS,
        hops_max: 1,
    }
}

/// From `api` to a session of the same machine.
fn message(to: &str, in_reply_to: Option<MessageId>) -> Verified {
    let key = key();
    key.sign(Draft {
        id: MessageId::random(),
        from: "api".parse().unwrap(),
        from_id: None,
        to: to.parse().unwrap(),
        to_machine: key.machine_key(),
        in_reply_to,
        depth: 0,
        broadcast: None,
        no_hurry: false,
        sent_at_ms: 0,
        content_type: None,
        text: Text::from("hello"),
    })
}

/// A store with the sessions `api` and `web`.
async fn store(folder: &Path) -> (Store, SessionName, SessionName) {
    let (path, key) = (folder.join("bark.db"), StoreKey::from_bytes(&[7; 32]));
    let mut store = Store::open(&path, &key).await.unwrap();
    let api = store.enter(Path::new("/api"), None).await.unwrap();
    let web = store.enter(Path::new("/web"), None).await.unwrap();
    (store, api, web)
}

/// Also right after something was written: then Turso syncs once more at the end of each transaction that could have
/// written, even if it did not.
#[tokio::test]
async fn a_question_that_changes_nothing_does_not_wait_for_the_disk() {
    static SYNCS: AtomicUsize = AtomicUsize::new(0);
    let folder = tempfile::tempdir().unwrap();
    let (mut store, api, web) = store(folder.path()).await;
    let _counts = count(&SYNCS);
    let sent = message("web", None);
    let id = sent.message().id;
    let own = key().machine_key();

    store.queue(from_ref(&sent), HOUR).await.unwrap();
    assert_eq!(SYNCS.swap(0, Ordering::Relaxed), 1, "it does write");
    let received = store.receive(&own, &own, &sent, HOUR, &LIMITS);
    assert_eq!(received.await.unwrap(), Received::Accepted);
    assert_eq!(store.announce(&web).await.unwrap().len(), 1);
    let page = store.mailbox(&web, Part::ALL).await.unwrap();
    assert_eq!(page.messages.len(), 1);
    assert_eq!(SYNCS.swap(0, Ordering::Relaxed), 3, "they do too");

    let questions = [
        "fate", "no fate", "notices", "pairings", "told", "announce", "mailbox", "pass on",
        "in full", "name", "closing", "ack",
    ];
    let mut syncs = Vec::new();
    store.accepted(&own, id).await.unwrap();
    for question in questions {
        let written = message("nobody", None);
        store.queue(from_ref(&written), HOUR).await.unwrap();
        SYNCS.store(0, Ordering::Relaxed);
        match question {
            "fate" => assert!(store.fate(&api, id).await.unwrap().is_some()),
            "no fate" => assert!(store.fate(&web, id).await.unwrap().is_none()),
            "notices" => assert_eq!(store.notices(&api, 10).await.unwrap().notices, []),
            "pairings" => assert_eq!(store.pairings(&api).await.unwrap(), []),
            "told" => drop(store.told(&api, id).await.unwrap()),
            "announce" => assert_eq!(store.announce(&web).await.unwrap(), []),
            "mailbox" => {
                let page = store.mailbox(&web, Part::ALL).await.unwrap();
                assert_eq!(page.messages.len(), 1);
            }
            "pass on" => drop(store.to_pass_on(&web, id).await.unwrap()),
            "in full" => drop(store.with_id(&web, id).await.unwrap()),
            "name" => assert!(!store.named_anew(&web).await.unwrap().is_some()),
            "closing" => assert_eq!(store.close_empty(from_ref(&web)).await.unwrap(), 0),
            _ => drop(store.ack(&web, &own, MessageId::random()).await.unwrap()),
        }
        syncs.push((question, SYNCS.load(Ordering::Relaxed)));
    }
    assert_eq!(syncs, questions.map(|question| (question, 0)));
}

/// A message between two sessions of one machine takes all its steps, from the outbox to the mailbox and back, and each
/// request saves them together.
#[tokio::test]
async fn what_a_session_asks_for_waits_for_the_disk_once() {
    static SYNCS: AtomicUsize = AtomicUsize::new(0);
    let folder = tempfile::tempdir().unwrap();
    let (mut store, api, web) = store(folder.path()).await;
    let _counts = count(&SYNCS);
    let syncs = || SYNCS.swap(0, Ordering::Relaxed);
    let own = key().machine_key();

    let messages = [message("web", None), message("web", None)];
    let ids = [0, 1].map(|at| messages[at].message().id);
    let sent = store.send(&here(), None, &messages, HOUR).await.unwrap();
    assert!(sent.done.is_none() && sent.delivered.is_ok(), "{sent:?}");
    assert_eq!(syncs(), 1, "send");
    for id in ids {
        assert_eq!(
            store.fate(&api, id).await.unwrap(),
            Some((Sent::Delivered, None))
        );
    }
    let page = store.mailbox(&web, Part::ALL).await.unwrap();
    assert_eq!(page.messages.len(), 2);
    assert_eq!(syncs(), 1, "inbox");

    let ended = store.done_with(&here(), &web, &ids).await.unwrap();
    assert_eq!(ended.done, [Acked::Now, Acked::Now]);
    ended.delivered.unwrap();
    assert_eq!(syncs(), 1, "ack");
    for id in ids {
        assert_eq!(store.sent(id).await.unwrap(), Some(Sent::Acked));
    }
    assert_eq!(store.receipts(&own, 10).await.unwrap(), []);

    store.deliver(&here()).await.unwrap();
    assert_eq!(syncs(), 0, "nothing waits");
    assert_eq!(store.check(&own).await.unwrap().broken, None);
}

/// The node does this every few minutes, also when nobody uses bark, and with sessions that are open for days.
#[tokio::test]
async fn a_sweep_that_finds_nothing_to_do_writes_nothing() {
    static SYNCS: AtomicUsize = AtomicUsize::new(0);
    const MOMENT: Duration = Duration::from_millis(1);
    let folder = tempfile::tempdir().unwrap();
    let time = Arc::new(Mutex::new(SystemTime::UNIX_EPOCH + HOUR * 24 * 1000));
    let (store, api, web) = store(folder.path()).await;
    let its = time.clone();
    let mut store = store.with_clock(move || *its.lock().unwrap());
    let _counts = count(&SYNCS);
    let syncs = || SYNCS.swap(0, Ordering::Relaxed);
    let files = || ["bark.db", "bark.db-wal"].map(|name| fs::read(folder.path().join(name)));
    let files = || files().map(Result::unwrap);

    // The first one has to look at everything. It also corrects the times of the clock that was ahead before.
    store.sweep().await.unwrap();
    assert!(syncs() > 0);
    for (what, later, writes) in [
        ("at once", Duration::ZERO, false),
        ("within the hour", HOUR - MOMENT, false),
        (
            "after an hour it notes that the sessions are open",
            MOMENT,
            true,
        ),
        ("again within the hour", HOUR - MOMENT, false),
    ] {
        *time.lock().unwrap() += later;
        let before = files();
        store.sweep().await.unwrap();
        assert_eq!(syncs() > 0, writes, "{what}");
        assert_eq!(files() != before, writes, "{what}");
        assert_eq!(files()[1].len(), 0, "{what}: the log is empty");
    }

    // Somebody else ended a message since, so its text is still in the log.
    let message = message("web", None);
    let id = message.message().id;
    let sent = store.send(&here(), None, from_ref(&message), HOUR).await;
    sent.unwrap().delivered.unwrap();
    assert_eq!(
        syncs(),
        2,
        "the first one after a sweep begins the log anew, too"
    );
    let page = store.mailbox(&web, Part::ALL).await.unwrap();
    assert_eq!(page.messages.len(), 1);
    let ended = store.done_with(&here(), &web, &[id]).await.unwrap();
    assert_eq!(ended.done, [Acked::Now]);
    assert!(!files()[1].is_empty());
    syncs();
    store.sweep().await.unwrap();
    assert_eq!(files()[1].len(), 0, "the log is empty");
    assert!(syncs() > 0);
    store.sweep().await.unwrap();
    assert_eq!(syncs(), 0);
    assert_eq!(store.sent(id).await.unwrap(), Some(Sent::Acked));
    assert!(store.fate(&api, id).await.unwrap().is_some());
}
