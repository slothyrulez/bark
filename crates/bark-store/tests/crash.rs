//! A process is killed while it writes, many times. What it said was stored must be there.

mod common;

use common::Handed;
use std::collections::HashMap;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::slice::from_ref;
use std::time::Duration;

use bark_proto::{Draft, EXPIRY_MAX, MachineKey, MessageId, SigningKey, Text, Verified};
use bark_store::{Comer, Here, Limits, Part, Sent, Store, StoreKey};

const DATABASE: &str = "BARK_CRASH_TEST_DATABASE";

fn key() -> StoreKey {
    StoreKey::from_bytes(&[7; 32])
}

fn here() -> MachineKey {
    SigningKey::from_bytes(&[1; 32]).machine_key()
}

fn message() -> Verified {
    let machine = SigningKey::from_bytes(&[1; 32]);
    machine.sign(Draft {
        id: MessageId::random(),
        from: "api".parse().unwrap(),
        from_id: None,
        to: "web".parse().unwrap(),
        to_machine: machine.machine_key(),
        in_reply_to: None,
        depth: 0,
        broadcast: None,
        no_hurry: false,
        sent_at_ms: 0,
        content_type: None,
        text: Text::from("x".repeat(600)),
    })
}

/// One long step: with each statement saved by itself, a kill in the middle would leave a table
/// that the next run cannot create again.
fn long_migration() -> String {
    let rows = "INSERT INTO many VALUES (1);".repeat(2000);
    format!("CREATE TABLE many (a INTEGER); {rows} CREATE TABLE last (a INTEGER)")
}

/// A session that goes on with one conversation, in the mailbox `web`. Whether it got that one, and no other.
async fn has_its_mailbox(store: &mut Store) -> bool {
    let (folder, conversation) = (Path::new("/web"), Some("one"));
    let comer = Comer {
        conversation,
        ..Comer::default()
    };
    let name = store.enter_as(folder, &comer).await.unwrap();
    store.leads_to(&name).await.unwrap() == Some(1) && name.as_str() == "web"
}

/// Its session has ended.
async fn closes(store: &mut Store) {
    let web = "web".parse().unwrap();
    store.leave(&web).await.unwrap();
    assert_eq!(store.close_empty(from_ref(&web)).await.unwrap(), 1);
}

/// Starts one of the programs below, which are this same file.
fn start(program: &str, path: &Path) -> Child {
    Command::new(std::env::current_exe().unwrap())
        .args(["--exact", program, "--ignored", "--nocapture"])
        .env(DATABASE, path)
        .stdout(Stdio::piped())
        .spawn()
        .unwrap()
}

fn path() -> PathBuf {
    std::env::var_os(DATABASE)
        .expect("only the tests below start this")
        .into()
}

#[tokio::test]
#[ignore = "a program for the test below"]
async fn writer() {
    let mut store = Store::open(&path(), &key()).await.unwrap();
    let web = store.enter(Path::new("/web"), None).await.unwrap();
    let limits = Limits {
        message_bytes: 1000,
        mailbox_messages: 10,
    };
    println!("\nready");
    loop {
        let message = message();
        store.queue(from_ref(&message), EXPIRY_MAX).await.unwrap();
        let id = message.message().id;
        println!("stored {id}");
        // The kill may come in any of these too.
        store.handed(&message, EXPIRY_MAX, &limits).await.unwrap();
        store.mailbox(&web, Part::ALL).await.unwrap();
        store.ack(&web, &here(), id).await.unwrap();
    }
}

/// Sends as the node does, together with the delivery on this machine.
#[tokio::test]
#[ignore = "a program for the test below"]
async fn sender() {
    let mut store = Store::open(&path(), &key()).await.unwrap();
    let web = store.enter(Path::new("/web"), None).await.unwrap();
    let here = Here {
        machine: here(),
        limits: Limits {
            message_bytes: 1000,
            // Each kill may leave two behind.
            mailbox_messages: 100,
        },
        hops_max: 1,
    };
    println!("\nready");
    loop {
        let messages = [message(), message()];
        let ids = [0, 1].map(|at| messages[at].message().id);
        let sent = store.send(&here, None, &messages, EXPIRY_MAX).await;
        sent.unwrap().delivered.unwrap();
        println!("stored {} {}", ids[0], ids[1]);
        store.mailbox(&web, Part::ALL).await.unwrap();
        let ended = store.done_with(&here, &web, &ids).await;
        ended.unwrap().delivered.unwrap();
        println!("ended {} {}", ids[0], ids[1]);
    }
}

#[tokio::test]
#[ignore = "a program for the test below"]
async fn migrator() {
    println!("\nready");
    Store::open_with(&path(), &key(), &[&long_migration()])
        .await
        .unwrap();
    println!("done");
}

#[tokio::test]
#[ignore = "a program for the test below"]
async fn closer() {
    let mut store = Store::open(&path(), &key()).await.unwrap();
    println!("\nready");
    loop {
        assert!(has_its_mailbox(&mut store).await);
        closes(&mut store).await;
        println!("closed");
    }
}

/// It is open or closed, and never both or neither: then its session would get another one.
#[tokio::test]
async fn a_mailbox_is_whole_when_the_process_is_killed_while_it_closes_or_opens() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("bark.db");
    for round in 0..30 {
        let mut child = start("closer", &path);
        let lines = BufReader::new(child.stdout.take().unwrap()).lines();
        let closed = lines.map(Result::unwrap).filter(|line| line == "closed");
        assert_eq!(closed.take(3).count(), 3, "round {round}");
        // Not always at the same place.
        std::thread::sleep(Duration::from_micros(150) * round);
        child.kill().unwrap();
        child.wait().unwrap();
        let mut store = Store::open(&path, &key()).await.unwrap();
        assert!(has_its_mailbox(&mut store).await, "round {round}");
        assert_eq!(store.mailboxes().await.unwrap().len(), 1, "round {round}");
        closes(&mut store).await;
        assert!(store.mailboxes().await.unwrap().is_empty());
        store.close().await.unwrap();
    }
}

#[tokio::test]
async fn nothing_stored_is_lost_when_the_process_is_killed() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("bark.db");
    let mut told = Vec::new();
    for round in 0..12 {
        let mut child = start("writer", &path);
        let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
        let mut wanted = 1 + round * 5;
        for line in lines.by_ref() {
            if let Some(id) = line.unwrap().strip_prefix("stored ") {
                told.push(id.to_owned());
                wanted -= 1;
                if wanted == 0 {
                    break;
                }
            }
        }
        child.kill().unwrap();
        child.wait().unwrap();
        // It went on until the kill. A last line may be cut short.
        let rest = lines
            .map(Result::unwrap)
            .filter(|line| line.len() == "stored ".len() + 36);
        told.extend(rest.map(|line| line["stored ".len()..].to_owned()));

        let store = Store::open(&path, &key()).await.unwrap();
        let found = store.queued(&here()).await.unwrap();
        let found: Vec<_> = found.iter().map(|message| message.id.to_string()).collect();
        // It may hold a message more than it said, stored just before the kill.
        assert!(
            found.len() >= told.len(),
            "round {round}: {} of {}",
            found.len(),
            told.len()
        );
        assert!(found.len() <= told.len() + 1, "round {round}");
        assert_eq!(found[..told.len()], told, "round {round}");
        told = found;

        // Each step has its row, and each row its step.
        assert_eq!(
            store.check(&here()).await.unwrap().broken,
            None,
            "round {round}"
        );
        let mut noted: HashMap<String, usize> = HashMap::new();
        for entry in store.history().await.unwrap() {
            *noted.entry(entry.id).or_default() += 1;
        }
        let tracks = store.tracks(&here(), None, usize::MAX).await.unwrap();
        let steps = tracks.iter().map(|it| (it.id.to_string(), it.steps.len()));
        assert_eq!(noted, steps.collect(), "round {round}");
    }
}

/// Each request is there as a whole or not at all: no message is found on its way, and what the session was told holds.
#[tokio::test]
async fn a_request_is_whole_or_not_there_when_the_process_is_killed() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("bark.db");
    let mut last = HashMap::new();
    for round in 0..12 {
        let mut child = start("sender", &path);
        let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
        // One request at least, however slow the machine is. The kill comes while it ends that, or later.
        let first = lines.find(|line| line.as_ref().unwrap().starts_with("stored "));
        assert!(first.is_some(), "round {round}: it ended by itself");
        std::thread::sleep(Duration::from_millis(7 * round));
        child.kill().unwrap();
        child.wait().unwrap();
        for line in first.into_iter().chain(lines).map(Result::unwrap) {
            let words: Vec<_> = line.split(' ').map(str::to_owned).collect();
            // A last line may be cut short.
            if let [what, one, two] = &words[..]
                && two.len() == 36
            {
                last.insert([one.clone(), two.clone()], what.clone());
            }
        }

        let store = Store::open(&path, &key()).await.unwrap();
        let waits = store.queued(&here()).await.unwrap();
        assert_eq!(waits, [], "round {round}");
        assert_eq!(store.receipts(&here(), 10).await.unwrap(), []);
        assert_eq!(
            store.check(&here()).await.unwrap().broken,
            None,
            "round {round}"
        );
        for (ids, what) in &last {
            let mut sent = Vec::new();
            for id in ids {
                sent.push(store.sent(id.parse().unwrap()).await.unwrap().unwrap());
            }
            assert_eq!(sent[0], sent[1], "round {round}: one without the other");
            let ended = what == "ended";
            assert!(!ended || sent[0] == Sent::Acked, "round {round}: {sent:?}");
        }
    }
}

#[tokio::test]
async fn a_migration_killed_halfway_is_done_or_undone_at_the_next_start() {
    let folder = tempfile::tempdir().unwrap();
    let migration = long_migration();
    // It fails unless the first one is there, and whole.
    let check = "CREATE TABLE checked (a INTEGER CHECK (a = 2000));
        INSERT INTO checked SELECT count(*) FROM many; INSERT INTO last VALUES (1)";
    // Each kill comes a little later, until the migration is faster than the kill. Where that is so too soon, the
    // steps were too long for this computer: the Macs that we tried do it all in 4 ms.
    let mut step = Duration::from_millis(8);
    let mut halfway = 0;
    while halfway < 3 {
        halfway = killed_later_and_later(folder.path(), step, &migration, check).await;
        step /= 2;
        assert!(!step.is_zero(), "only {halfway} were killed halfway");
    }
}

/// How many migrations were killed before they were done, each this much later than the one before.
async fn killed_later_and_later(
    folder: &Path,
    step: Duration,
    migration: &str,
    check: &str,
) -> u32 {
    for round in 0.. {
        let path = folder.join(format!("{}-{round}.db", step.as_nanos()));
        let mut child = start("migrator", &path);
        let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
        assert!(lines.any(|line| line.unwrap() == "ready"));
        std::thread::sleep(step * round);
        child.kill().unwrap();
        child.wait().unwrap();
        let done = lines.any(|line| line.unwrap() == "done");
        let store = Store::open_with(&path, &key(), &[migration, check]).await;
        store.unwrap_or_else(|error| panic!("round {round}: {error}"));
        if done {
            return round;
        }
    }
    unreachable!()
}
