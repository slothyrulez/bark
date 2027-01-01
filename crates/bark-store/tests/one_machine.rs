//! Two sessions of one machine: the same store is both the sender's and the receiver's.

mod common;

use common::Handed;
use std::path::{Path, PathBuf};
use std::slice::from_ref;
use std::time::Duration;

use bark_proto::{Draft, End, MessageId, SigningKey, Text};
use bark_store::{Acked, Limits, Part, Receipt, Received, Sent, Store, StoreKey};

const LIMITS: Limits = Limits {
    message_bytes: 100,
    mailbox_messages: 2,
};
const HOUR: Duration = Duration::from_secs(60 * 60);

/// As after a restart.
async fn open(path: &Path) -> Store {
    let store = Store::open(path, &StoreKey::from_bytes(&[7; 32])).await;
    store.unwrap()
}

#[tokio::test]
async fn a_message_to_the_own_machine_takes_every_step_and_survives_a_restart_after_each() {
    let folder = tempfile::tempdir().unwrap();
    let path: PathBuf = folder.path().join("bark.db");
    let key = SigningKey::from_bytes(&[1; 32]);
    let own = key.machine_key();
    let mut store = open(&path).await;
    let api = store.enter(Path::new("/api"), None).await.unwrap();
    let web = store.enter(Path::new("/web"), None).await.unwrap();

    let message = key.sign(Draft {
        id: MessageId::random(),
        from: api,
        from_id: None,
        to: web.clone(),
        to_machine: own,
        in_reply_to: None,
        depth: 0,
        broadcast: None,
        no_hurry: false,
        sent_at_ms: 0,
        content_type: None,
        text: Text::from("hello"),
    });
    let id = message.message().id;
    store.queue(from_ref(&message), HOUR).await.unwrap();
    drop(store);

    let mut store = open(&path).await;
    let offered = store.offered(&own, 10).await.unwrap();
    assert_eq!(offered.len(), 1);
    let received = store.handed(&message, offered[0].expires_in, &LIMITS);
    assert_eq!(received.await.unwrap(), Received::Accepted);
    drop(store);

    // It stopped before it noted that the message was accepted, so it offers it again.
    let mut store = open(&path).await;
    assert_eq!(store.offered(&own, 10).await.unwrap().len(), 1);
    let received = store.handed(&message, HOUR, &LIMITS).await.unwrap();
    assert_eq!(received, Received::Accepted);
    store.accepted(&own, id).await.unwrap();
    drop(store);

    let mut store = open(&path).await;
    assert_eq!(store.sent(id).await.unwrap(), Some(Sent::Delivered));
    assert!(store.offered(&own, 10).await.unwrap().is_empty());
    let waiting = store.mailbox(&web, Part::ALL).await.unwrap().messages;
    assert_eq!(waiting.len(), 1, "once, although it was received twice");
    assert_eq!(&waiting[0].message, message.message());
    assert_eq!(store.ack(&web, &own, id).await.unwrap(), Acked::Now);
    drop(store);

    let mut store = open(&path).await;
    let receipt = Receipt {
        id,
        end: End::Acked,
    };
    assert_eq!(store.receipts(&own, 10).await.unwrap(), [receipt]);
    store.ended(&own, receipt).await.unwrap();
    drop(store);

    let mut store = open(&path).await;
    assert_eq!(store.sent(id).await.unwrap(), Some(Sent::Acked));
    assert_eq!(store.receipts(&own, 10).await.unwrap(), [receipt]);
    store.confirmed(&own, id).await.unwrap();
    assert!(store.receipts(&own, 10).await.unwrap().is_empty());
}
