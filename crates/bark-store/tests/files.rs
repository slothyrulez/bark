//! What the store knows of the files that lie beside it: which message they are of, and who still needs them.

use std::collections::HashSet;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use bark_proto::{Draft, MachineKey, MessageId, SentFile, SessionName, SigningKey, Text, Verified};
use bark_store::{Here, Kept, Limits, Part, Received, Store, StoreKey};
use tempfile::TempDir;

const HOUR: Duration = Duration::from_secs(60 * 60);
const DAY: Duration = Duration::from_secs(24 * 60 * 60);

const LIMITS: Limits = Limits {
    message_bytes: 100,
    mailbox_messages: 1,
};

fn key(number: u8) -> SigningKey {
    SigningKey::from_bytes(&[number; 32])
}

fn own() -> MachineKey {
    key(1).machine_key()
}

fn here() -> Here {
    Here {
        machine: own(),
        limits: LIMITS,
        hops_max: 1,
    }
}

fn files() -> Vec<SentFile> {
    let file = |name: &str, bytes| SentFile {
        name: name.into(),
        bytes,
        hash: "ab".repeat(32).parse().unwrap(),
    };
    vec![file("a", 1), file("b/c", 0)]
}

fn draft(id: MessageId) -> Draft {
    Draft {
        id,
        from: "api".parse().unwrap(),
        from_id: None,
        to: "web".parse().unwrap(),
        to_machine: own(),
        in_reply_to: None,
        depth: 0,
        broadcast: None,
        no_hurry: false,
        sent_at_ms: 0,
        content_type: None,
        text: Text::from("hello"),
    }
}

fn message(by: u8, id: MessageId, files: Vec<SentFile>) -> Verified {
    key(by).sign_with_files(draft(id), files)
}

/// With a clock that a test can set.
async fn store() -> (TempDir, Store, SessionName, Arc<Mutex<SystemTime>>) {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("bark.db");
    let store = Store::open(&path, &StoreKey::from_bytes(&[7; 32])).await;
    let time = Arc::new(Mutex::new(SystemTime::UNIX_EPOCH + DAY * 20_000));
    let its = Arc::clone(&time);
    let mut store = store.unwrap().with_clock(move || *its.lock().unwrap());
    for name in ["api", "web"] {
        store.enter(Path::new(name), None).await.unwrap();
    }
    (folder, store, "web".parse().unwrap(), time)
}

#[tokio::test]
async fn it_says_which_files_a_message_has_as_long_as_it_waits() {
    let (_folder, mut store, web, _) = store().await;
    let [first, second, plain] = [0; 3].map(|_| MessageId::random());
    let own = own();
    assert_eq!(store.kept(&own, &own, first).await.unwrap(), Kept::No);

    let messages = [message(1, first, files()), message(1, second, files())];
    store.send(&here(), None, &messages, HOUR).await.unwrap();
    // The second one waits in the outbox, because the mailbox is full.
    for id in [first, second] {
        assert_eq!(
            store.kept(&own, &own, id).await.unwrap(),
            Kept::Waits(files())
        );
    }
    let other = key(2).machine_key();
    assert_eq!(store.kept(&own, &other, first).await.unwrap(), Kept::No);

    store.mailbox(&web, Part::ALL).await.unwrap();
    store.done_with(&here(), &web, &[first]).await.unwrap();
    assert_eq!(store.kept(&own, &own, first).await.unwrap(), Kept::Ended);
    assert_eq!(
        store.kept(&own, &own, second).await.unwrap(),
        Kept::Waits(files())
    );

    store.mailbox(&web, Part::ALL).await.unwrap();
    store.done_with(&here(), &web, &[second]).await.unwrap();
    let message = message(1, plain, Vec::new());
    store.send(&here(), None, &[message], HOUR).await.unwrap();
    assert_eq!(
        store.kept(&own, &own, plain).await.unwrap(),
        Kept::Waits(Vec::new())
    );
}

/// Not the files of one from here to another machine: they are read where they lie.
#[tokio::test]
async fn a_message_to_another_machine_keeps_no_files_here() {
    let (_folder, mut store, _, _) = store().await;
    let (own, id) = (own(), MessageId::random());
    let draft = Draft {
        to_machine: key(2).machine_key(),
        ..draft(id)
    };
    let message = key(1).sign_with_files(draft, files());
    store.send(&here(), None, &[message], HOUR).await.unwrap();
    assert_eq!(store.kept(&own, &own, id).await.unwrap(), Kept::No);
    assert!(store.needs_files(&own, DAY).await.unwrap().is_empty());
}

#[tokio::test]
async fn files_are_needed_until_some_time_after_the_end() {
    let (_folder, mut store, web, time) = store().await;
    let own = own();
    let [here_first, waits, there] = [0; 3].map(|_| MessageId::random());
    let messages = [message(1, here_first, files()), message(1, waits, files())];
    store.send(&here(), None, &messages, 2 * DAY).await.unwrap();
    let needs = async |store: &Store| store.needs_files(&own, 7 * DAY).await.unwrap();
    assert_eq!(needs(&store).await, HashSet::from([here_first, waits]));

    store.mailbox(&web, Part::ALL).await.unwrap();
    store.done_with(&here(), &web, &[here_first]).await.unwrap();
    store.mailbox(&web, Part::ALL).await.unwrap();
    store.done_with(&here(), &web, &[waits]).await.unwrap();
    let theirs = message(2, there, files());
    let by = key(2).machine_key();
    let received = store.receive(&own, &by, &theirs, HOUR, &LIMITS).await;
    assert_eq!(received.unwrap(), Received::Accepted);

    // One from another machine ends by its time, and counts from there.
    *time.lock().unwrap() += DAY;
    store.sweep().await.unwrap();
    assert_eq!(
        needs(&store).await,
        HashSet::from([here_first, waits, there])
    );
    *time.lock().unwrap() += 6 * DAY - Duration::from_millis(1);
    assert_eq!(
        needs(&store).await,
        HashSet::from([here_first, waits, there])
    );
    *time.lock().unwrap() += Duration::from_millis(1);
    assert_eq!(needs(&store).await, HashSet::from([there]));
    *time.lock().unwrap() += DAY;
    assert!(needs(&store).await.is_empty());
}

/// Nobody got it, so nobody needs its files, and nobody waits seven days for that.
#[tokio::test]
async fn a_message_that_never_arrived_needs_no_files() {
    let (_folder, mut store, web, time) = store().await;
    let own = own();
    let [first, second] = [0; 2].map(|_| MessageId::random());
    let messages = [message(1, first, files())];
    store.send(&here(), None, &messages, 9 * DAY).await.unwrap();
    let messages = [message(1, second, files())];
    store.send(&here(), None, &messages, HOUR).await.unwrap();
    store.mailbox(&web, Part::ALL).await.unwrap();
    *time.lock().unwrap() += 2 * HOUR;
    store.sweep().await.unwrap();
    assert_eq!(store.kept(&own, &own, second).await.unwrap(), Kept::Ended);
    let needs = store.needs_files(&own, 7 * DAY).await.unwrap();
    assert_eq!(needs, HashSet::from([first]));
}

/// A thousand names are longer than most texts, and an agent gets all of a page at once.
#[tokio::test]
async fn a_page_counts_the_names_of_files() {
    let (_folder, mut store, web, _) = store().await;
    let here = Here {
        limits: Limits {
            mailbox_messages: 5,
            ..LIMITS
        },
        ..here()
    };
    let many = || {
        let one = &files()[0];
        let name = |number| format!("{number}{}", "n".repeat(90));
        let files = (0..10).map(|number| SentFile {
            name: name(number),
            ..one.clone()
        });
        files.collect()
    };
    let messages = [0; 2].map(|_| message(1, MessageId::random(), many()));
    store.send(&here, None, &messages, HOUR).await.unwrap();
    let part = |bytes| Part { bytes, ..Part::ALL };
    let page = store.mailbox(&web, part(3000)).await.unwrap();
    assert_eq!((page.messages.len(), page.more), (1, 1));
    let page = store.mailbox(&web, part(6000)).await.unwrap();
    assert_eq!((page.messages.len(), page.more), (2, 0));
}
