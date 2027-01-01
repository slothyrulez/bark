//! A write that fails must leave nothing half stored, and must not stop the writes after it.

mod common;

use common::Handed;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::slice::from_ref;

use bark_proto::{Draft, EXPIRY_MAX, End, MessageId, Refusal, SigningKey, Text, Verified};
use bark_store::{Limits, Pairing, Part, Partner, Receipt, Received, Sent, Store, StoreKey};
use rustix::process::{Resource, getrlimit, setrlimit};

const DATABASE: &str = "BARK_FULL_DISK_TEST_DATABASE";

const LIMITS: Limits = Limits {
    message_bytes: 10_000,
    mailbox_messages: 10,
};

fn machine(number: u8) -> SigningKey {
    SigningKey::from_bytes(&[number; 32])
}

fn message(from: &SigningKey) -> Verified {
    message_to("web", from)
}

fn message_to(to: &str, from: &SigningKey) -> Verified {
    message_as(to, from, false)
}

/// To this machine.
fn message_as(to: &str, from: &SigningKey, no_hurry: bool) -> Verified {
    from.sign(Draft {
        id: MessageId::random(),
        from: "api".parse().unwrap(),
        from_id: None,
        to: to.parse().unwrap(),
        to_machine: machine(1).machine_key(),
        in_reply_to: None,
        depth: 0,
        broadcast: None,
        no_hurry,
        sent_at_ms: 0,
        content_type: None,
        text: Text::from("x".repeat(600)),
    })
}

/// No file of this process may grow past `size`: to the database this looks like a full disk.
fn limit_files(size: Option<u64>) {
    let mut limit = getrlimit(Resource::Fsize);
    limit.current = size;
    setrlimit(Resource::Fsize, limit).unwrap();
}

fn log_size(path: &Path) -> u64 {
    let mut log = path.as_os_str().to_owned();
    log.push("-wal");
    std::fs::metadata(log).unwrap().len()
}

#[tokio::test]
#[ignore = "a program for the test below"]
async fn full_disk() {
    let path: PathBuf = std::env::var_os(DATABASE)
        .expect("only the test below starts this")
        .into();
    let mut store = Store::open(&path, &StoreKey::from_bytes(&[7; 32]))
        .await
        .unwrap();
    store.enter(Path::new("/web"), None).await.unwrap();
    let (sent, coming) = (message(&machine(1)), message(&machine(2)));
    let here = sent.message().to_machine;
    let id = sent.message().id;
    let web = "web".parse().unwrap();
    let end = End::Acked;
    let receipt = Receipt { id, end };
    store.queue(from_ref(&sent), EXPIRY_MAX).await.unwrap();

    // Their sessions have ended. One of them is closed.
    let (shop, yard) = ("shop".parse().unwrap(), "yard".parse().unwrap());
    for folder in ["/shop", "/yard"] {
        let its = store.enter(Path::new(folder), None).await.unwrap();
        store.leave(&its).await.unwrap();
    }
    assert_eq!(store.close_empty(from_ref(&yard)).await.unwrap(), 1);
    let mailboxes = store.mailboxes().await.unwrap();

    // Somebody else, whose pairing ends below.
    let partner = |number: u8| Partner {
        machine: machine(number).machine_key(),
        link: [number; 32],
        address: "192.0.2.7:4500".parse().unwrap(),
    };
    let [nook, attic] = ["nook", "attic"].map(|label| label.parse().unwrap());
    store.pair(&here, &nook, &partner(2)).await.unwrap();
    store.invite(&attic, &[9; 16]).await.unwrap();

    let steps = store.history().await.unwrap();
    assert_eq!(steps.len(), 2);

    for _ in 0..2 {
        limit_files(Some(log_size(&path)));
        let failed = [
            store.accepted(&here, id).await.err(),
            store.refused(&here, id, Refusal::MailboxFull).await.err(),
            store.ended(&here, receipt).await.err(),
            store.rename(&web, &"site".parse().unwrap()).await.err(),
            store.handed(&coming, EXPIRY_MAX, &LIMITS).await.err(),
            store.refused(&here, id, Refusal::TooLarge).await.err(),
            store
                .queue(from_ref(&message(&machine(1))), EXPIRY_MAX)
                .await
                .err(),
            store.spend(&here, &[9; 16], &partner(3)).await.err(),
            store.pair(&here, &attic, &partner(3)).await.err(),
            store.unpair(&nook).await.err(),
            store.close_empty(from_ref(&shop)).await.err(),
            store.enter(Path::new("/yard"), None).await.err(),
            store
                .handed(&message_to("yard", &machine(1)), EXPIRY_MAX, &LIMITS)
                .await
                .err(),
        ];
        for error in failed {
            let error = error.expect("the disk is full");
            // The node writes it to its log, which is not encrypted.
            let said = format!("{error} {error:?}");
            assert!(!said.contains("xxx"), "{said}");
        }
        limit_files(None);
        assert_eq!(store.mailbox(&web, Part::ALL).await.unwrap().messages, []);
        assert_eq!(store.sent(id).await.unwrap(), Some(Sent::Queued));
        assert_eq!(
            store
                .notices(&"api".parse().unwrap(), usize::MAX)
                .await
                .unwrap()
                .notices,
            []
        );
        assert_eq!(store.queued(&here).await.unwrap().len(), 1);
        // One mailbox did not close, and the other one did not open.
        assert_eq!(store.mailboxes().await.unwrap(), mailboxes);
        assert!(store.closed_for(&shop).await.unwrap().is_none());
        assert!(store.closed_for(&yard).await.unwrap().is_some());
        let paired = store.machines().await.unwrap();
        assert_eq!((paired.len(), &paired[0].label), (1, &nook));
        // The step and its row fail together.
        assert_eq!(store.history().await.unwrap(), steps);
        assert_eq!(store.check(&here).await.unwrap().broken, None);
    }

    let received = store.handed(&coming, EXPIRY_MAX, &LIMITS).await.unwrap();
    assert_eq!(received, Received::Accepted);
    assert_eq!(store.close_empty(from_ref(&shop)).await.unwrap(), 1);
    assert_eq!(store.enter(Path::new("/yard"), None).await.unwrap(), yard);
    // The invite was not used up.
    let paired = store.spend(&here, &[9; 16], &partner(4)).await.unwrap();
    assert_eq!(paired, Pairing::Done { before: None });
    store.refused(&here, id, Refusal::TooLarge).await.unwrap();
    drop(store);
    let mut store = Store::open(&path, &StoreKey::from_bytes(&[7; 32]))
        .await
        .unwrap();
    assert_eq!(
        store.mailbox(&web, Part::ALL).await.unwrap().messages.len(),
        1
    );
    assert_eq!(store.sent(id).await.unwrap(), Some(Sent::Refused));
    let steps = store.history().await.unwrap();
    let kinds: Vec<_> = steps.iter().map(|step| step.kind.as_str()).collect();
    assert_eq!(
        kinds,
        ["queued", "paired", "arrived", "paired", "refused", "listed"]
    );
    assert_eq!(store.check(&here).await.unwrap().broken, None);

    // What a session has heard counts, although that cannot be written. Whatever comes next writes it.
    for next in ["news", "announce", "sweep"] {
        let new = message(&machine(1));
        store.handed(&new, EXPIRY_MAX, &LIMITS).await.unwrap();
        let (from, told) = store.news(&web).await.unwrap();
        assert!(!from.is_empty(), "{next}");
        limit_files(Some(log_size(&path)));
        store.heard(&told).await.unwrap_err();
        assert_eq!(store.news(&web).await.unwrap().0, [], "{next}");
        store.announce(&web).await.unwrap_err();
        limit_files(None);
        match next {
            "news" => assert_eq!(store.news(&web).await.unwrap().0, []),
            "announce" => assert_eq!(store.announce(&web).await.unwrap(), []),
            _ => store.sweep().await.unwrap(),
        }
        drop(store);
        store = Store::open(&path, &StoreKey::from_bytes(&[7; 32]))
            .await
            .unwrap();
        assert_eq!(store.news(&web).await.unwrap().0, [], "{next}");
    }

    // One in no hurry that came meanwhile wakes nobody by itself, also when that is all that is left to tell.
    let [loud, quiet, later] =
        [false, true, false].map(|quiet| message_as("web", &machine(1), quiet));
    store.handed(&loud, EXPIRY_MAX, &LIMITS).await.unwrap();
    let (_, told) = store.news(&web).await.unwrap();
    store.handed(&quiet, EXPIRY_MAX, &LIMITS).await.unwrap();
    limit_files(Some(log_size(&path)));
    store.heard(&told).await.unwrap_err();
    assert_eq!(store.news(&web).await.unwrap().0, []);
    limit_files(None);
    assert_eq!(store.news(&web).await.unwrap().0, []);
    store.handed(&later, EXPIRY_MAX, &LIMITS).await.unwrap();
    assert_eq!(store.news(&web).await.unwrap().0.len(), 2);
    println!("all checked");
}

/// The node serves its sessions on several threads.
#[tokio::test]
async fn the_work_can_move_between_threads() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("bark.db");
    let work = async move {
        let key = StoreKey::from_bytes(&[7; 32]);
        let mut store = Store::open(&path, &key).await.unwrap();
        store.enter(Path::new("/web"), None).await.unwrap();
        store
            .handed(&message(&machine(2)), EXPIRY_MAX, &LIMITS)
            .await
            .unwrap()
    };
    assert_eq!(tokio::spawn(work).await.unwrap(), Received::Accepted);
}

/// In a process of its own, because the limit holds for the whole process.
#[test]
fn d07_after_a_full_disk_the_store_works_again() {
    let folder = tempfile::tempdir().unwrap();
    // Without the trap, the first write past the limit ends the process.
    let run = Command::new("sh")
        .args(["-c", "trap '' XFSZ; exec \"$0\" \"$@\""])
        .arg(std::env::current_exe().unwrap())
        .args(["--exact", "full_disk", "--ignored", "--nocapture"])
        .env(DATABASE, folder.path().join("bark.db"))
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&run.stdout);
    let errors = String::from_utf8_lossy(&run.stderr);
    assert!(said.contains("all checked"), "{said}{errors}");
}
