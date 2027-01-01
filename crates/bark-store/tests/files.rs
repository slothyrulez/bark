//! What the store knows of the files that lie beside it: which message they are of, and who still needs them.

use std::collections::HashSet;
use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt as _;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use bark_proto::{
    Draft, End, MachineKey, MessageId, Refusal, SentFile, SessionName, SigningKey, Text, Verified,
};
use bark_store::{
    FilesFrom, Here, Kept, Limits, Part, Partner, Receipt, Received, Store, StoreKey, ToGive,
};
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
    let needs_of = async |store: &Store| store.needs_files_of(&by, 7 * DAY).await.unwrap();
    assert_eq!(needs_of(&store).await, [there]);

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
    assert_eq!(needs_of(&store).await, [there]);
    *time.lock().unwrap() += DAY;
    assert!(needs(&store).await.is_empty());
    assert!(needs_of(&store).await.is_empty());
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

fn from() -> FilesFrom {
    FilesFrom {
        // No text.
        folder: OsStr::from_bytes(b"/src/\xff\xfe").into(),
        disk: 7,
        number: u64::MAX,
    }
}

async fn sends(store: &mut Store, messages: &[Verified], expires_in: Duration) {
    let (here, from) = (here(), from());
    let sent = store.send_with_files(&here, messages, expires_in, &from);
    sent.await.unwrap().delivered.unwrap();
}

fn to_other(to: &str, files: Vec<SentFile>) -> Verified {
    let draft = Draft {
        to: to.parse().unwrap(),
        to_machine: key(2).machine_key(),
        ..draft(MessageId::random())
    };
    key(1).sign_with_files(draft, files)
}

#[tokio::test]
async fn the_folder_of_files_for_another_machine_is_known_until_that_has_them() {
    let (_folder, mut store, _, time) = store().await;
    let other = key(2).machine_key();
    let sent = [(); 5].map(|()| to_other("web", files()));
    let ids = sent.each_ref().map(|it| it.message().id);
    let [taken, refused, ended, unpaired, expired] = ids;
    let partner = Partner {
        machine: other,
        link: [2; 32],
        address: "127.0.0.1:1".parse().unwrap(),
    };
    let label = "desk".parse().unwrap();
    store.pair(&own(), &label, &partner).await.unwrap();
    for (message, hours) in sent.iter().zip([2, 2, 2, 2, 1]) {
        let message = std::slice::from_ref(message);
        sends(&mut store, message, HOUR * hours).await;
    }
    let gives = ToGive::Files {
        files: files(),
        from: from(),
        expires_in: 2 * HOUR,
    };
    assert_eq!(store.to_give(&other, taken).await.unwrap(), gives);
    // Not to anybody else, and not for an id that nobody has.
    for (to, id) in [
        (key(3).machine_key(), taken),
        (own(), taken),
        (other, MessageId::random()),
    ] {
        assert_eq!(store.to_give(&to, id).await.unwrap(), ToGive::Nothing);
    }
    // It is tried again.
    let full = Refusal::MailboxFull;
    store.refused(&other, refused, full).await.unwrap();
    assert_eq!(store.to_give(&other, refused).await.unwrap(), gives);

    store.accepted(&other, taken).await.unwrap();
    let wrong = Refusal::TooLarge;
    store.refused(&other, refused, wrong).await.unwrap();
    let end = End::Acked;
    store
        .ended(&other, Receipt { id: ended, end })
        .await
        .unwrap();
    *time.lock().unwrap() += HOUR;
    // Also before anybody has looked at what is over.
    assert_eq!(store.to_give(&other, expired).await.unwrap(), ToGive::Over);
    store.sweep().await.unwrap();
    store.unpair(&label).await.unwrap();
    for id in [taken, refused, ended, unpaired, expired] {
        assert_eq!(store.to_give(&other, id).await.unwrap(), ToGive::Over);
    }
}

/// Neither what is left of a message nor what is written of it for good names the folder.
#[tokio::test]
async fn the_folder_goes_with_the_text() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("bark.db");
    let mut store = Store::open(&path, &StoreKey::from_bytes(&[7; 32]))
        .await
        .unwrap();
    store.enter(Path::new("api"), None).await.unwrap();
    let other = key(2).machine_key();
    let message = [to_other("web", files())];
    sends(&mut store, &message, HOUR).await;
    store
        .accepted(&other, message[0].message().id)
        .await
        .unwrap();
    store.close().await.unwrap();
    let count =
        "CREATE TABLE seen AS SELECT count(*) AS n FROM outbox WHERE files_from IS NOT NULL;
        CREATE TABLE alarm (n INTEGER CHECK (n = 0)); INSERT INTO alarm SELECT n FROM seen";
    let migrations = [Store::migrations(), &[count]].concat();
    let key = StoreKey::from_bytes(&[7; 32]);
    Store::open_with(&path, &key, &migrations).await.unwrap();
}

/// What stays on this machine was copied, so nobody reads it there again.
#[tokio::test]
async fn files_for_this_machine_have_no_folder() {
    let (_folder, mut store, ..) = store().await;
    let id = MessageId::random();
    let messages = [message(1, id, files())];
    sends(&mut store, &messages, HOUR).await;
    assert_eq!(store.to_give(&own(), id).await.unwrap(), ToGive::Nothing);
}

/// Each is to another mailbox, so none waits for one before it.
#[tokio::test]
async fn messages_with_files_hide_none_without() {
    let (_folder, mut store, ..) = store().await;
    let other = key(2).machine_key();
    let mut with = Vec::new();
    for number in 0..20 {
        let message = [to_other(&format!("a{number}"), files())];
        sends(&mut store, &message, HOUR).await;
        with.push(message[0].message().id);
    }
    let mut without = Vec::new();
    for number in 0..20 {
        let message = [to_other(&format!("b{number}"), Vec::new())];
        store.queue(&message, HOUR).await.unwrap();
        without.push(message[0].message().id);
    }
    let offered = async |store: &Store, at_most| {
        let offered = store.offered(&other, at_most).await.unwrap();
        offered.iter().map(|it| it.id).collect::<Vec<_>>()
    };
    let expected = [&with[..1], &without[..15]].concat();
    assert_eq!(offered(&store, 16).await, expected);
    assert_eq!(offered(&store, 1).await, with[..1]);
    // One that has to wait goes behind the others with files too.
    store
        .refused(&other, with[0], Refusal::MailboxFull)
        .await
        .unwrap();
    let expected = [&with[1..2], &without[..15]].concat();
    assert_eq!(offered(&store, 16).await, expected);
    store.accepted(&other, with[1]).await.unwrap();
    assert_eq!(offered(&store, 16).await[0], with[2]);
    assert_eq!(offered(&store, 100).await.len(), 21);
}
