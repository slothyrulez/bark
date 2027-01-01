mod common;

use common::Handed;
use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::slice::from_ref;

use bark_proto::{Draft, EXPIRY_MAX, MachineKey, MessageId, SigningKey, Text, Verified};
use bark_store::{Limits, Part, Store, StoreError, StoreKey};
use tempfile::TempDir;

fn key() -> StoreKey {
    StoreKey::from_bytes(&[7; 32])
}

/// The machine the test messages are for.
fn here() -> MachineKey {
    SigningKey::from_bytes(&[1; 32]).machine_key()
}

fn folder() -> (TempDir, PathBuf) {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("bark.db");
    (folder, path)
}

fn message(text: &str) -> Verified {
    let machine = SigningKey::from_bytes(&[1; 32]);
    machine.sign(Draft {
        id: MessageId::random(),
        from: "the-sending-session".parse().unwrap(),
        from_id: None,
        to: "web".parse().unwrap(),
        to_machine: machine.machine_key(),
        in_reply_to: None,
        depth: 0,
        broadcast: None,
        no_hurry: false,
        sent_at_ms: 1_766_000_000_000,
        content_type: None,
        text: Text::from(text),
    })
}

/// Every file in the folder, by name.
fn files(folder: &TempDir) -> BTreeMap<String, Vec<u8>> {
    fs::read_dir(folder.path())
        .unwrap()
        .map(|entry| entry.unwrap())
        .map(|entry| {
            let name = entry.file_name().into_string().unwrap();
            (name, fs::read(entry.path()).unwrap())
        })
        .collect()
}

#[tokio::test]
async fn what_is_stored_is_there_after_reopening_in_order() {
    let (_folder, path) = folder();
    let messages = [message("one"), message("two"), message("three")];
    let mut store = Store::open(&path, &key()).await.unwrap();
    assert_eq!(store.queued(&here()).await.unwrap(), []);
    for message in &messages {
        store.queue(from_ref(message), EXPIRY_MAX).await.unwrap();
    }
    drop(store);

    let store = Store::open(&path, &key()).await.unwrap();
    let found = store.queued(&here()).await.unwrap();
    assert_eq!(found, messages.map(Verified::into_message));
}

#[tokio::test]
async fn the_text_is_in_no_file() {
    let (folder, path) = folder();
    let text = "hunter2 ".repeat(1000);
    let mut store = Store::open(&path, &key()).await.unwrap();
    store
        .queue(from_ref(&message(&text)), EXPIRY_MAX)
        .await
        .unwrap();

    let nowhere = || {
        let files = files(&folder);
        let size: usize = files.values().map(Vec::len).sum();
        assert!(size > text.len(), "the message is on disk");
        for (name, bytes) in files {
            for secret in ["hunter2", "the-sending-session", "CREATE TABLE"] {
                let found = bytes
                    .windows(secret.len())
                    .any(|at| at == secret.as_bytes());
                assert!(!found, "{secret} is in {name}");
            }
        }
    };
    nowhere();
    drop(store);
    nowhere();
}

#[tokio::test]
async fn a_wrong_key_is_an_error_and_changes_nothing() {
    let (folder, path) = folder();
    let mut store = Store::open(&path, &key()).await.unwrap();
    store
        .queue(from_ref(&message("one")), EXPIRY_MAX)
        .await
        .unwrap();
    drop(store);
    let before = files(&folder);

    let error = Store::open(&path, &StoreKey::generate())
        .await
        .err()
        .unwrap();
    assert!(matches!(error, StoreError::WrongKey), "{error:?}");
    assert!(files(&folder) == before, "a file changed");
    assert_eq!(
        Store::open(&path, &key())
            .await
            .unwrap()
            .queued(&here())
            .await
            .unwrap()
            .len(),
        1
    );
}

/// Turso keeps what is new in the second file, and would go on without it as if nothing was lost.
#[tokio::test]
async fn a_database_that_lost_one_of_its_files_is_an_error_and_is_kept() {
    for closed in [false, true] {
        for lost in ["bark.db", "bark.db-wal"] {
            for emptied in [false, true] {
                // After a close the second file is empty. With both empty, nothing tells the
                // database from one that was only begun.
                if emptied && (closed || lost == "bark.db-wal") {
                    continue;
                }
                let (folder, path) = folder();
                let mut store = Store::open(&path, &key()).await.unwrap();
                store
                    .queue(from_ref(&message("one")), EXPIRY_MAX)
                    .await
                    .unwrap();
                if closed {
                    store.close().await.unwrap();
                } else {
                    drop(store);
                }
                let lost_path = folder.path().join(lost);
                fs::remove_file(&lost_path).unwrap();
                if emptied {
                    fs::write(&lost_path, "").unwrap();
                }
                let before = files(&folder);
                let case = format!("{lost}, closed: {closed}, emptied: {emptied}");
                let error = Store::open(&path, &key()).await.err().expect(&case);
                assert!(matches!(error, StoreError::Incomplete), "{case}: {error:?}");
                assert!(files(&folder) == before, "{case}: a file changed");
                assert!(Store::exists(&path).unwrap(), "{case}");
            }
        }
    }
}

#[tokio::test]
async fn closing_puts_everything_in_the_main_file() {
    let (folder, path) = folder();
    assert!(!Store::exists(&path).unwrap());
    let mut store = Store::open(&path, &key()).await.unwrap();
    let message = message("one");
    store.queue(from_ref(&message), EXPIRY_MAX).await.unwrap();
    store.close().await.unwrap();
    assert_eq!(files(&folder)["bark.db-wal"], b"");
    let store = Store::open(&path, &key()).await.unwrap();
    assert_eq!(
        store.queued(&here()).await.unwrap(),
        [message.into_message()]
    );
}

/// Otherwise all of it could be in the second file only, and the main one would look new.
#[tokio::test]
async fn an_open_database_is_complete_in_the_main_file() {
    let (folder, path) = folder();
    for _ in 0..2 {
        let mut store = Store::open(&path, &key()).await.unwrap();
        assert_eq!(files(&folder)["bark.db-wal"], b"");
        store
            .queue(from_ref(&message("one")), EXPIRY_MAX)
            .await
            .unwrap();
        assert_ne!(files(&folder)["bark.db-wal"], b"");
    }
}

#[test]
fn a_path_that_cannot_be_looked_at_is_an_error() {
    let (_folder, path) = folder();
    fs::write(&path, "").unwrap();
    assert!(Store::exists(&path.join("bark.db")).is_err());
}

/// The process ended while it made the database. There is nothing in it to lose.
#[tokio::test]
async fn a_database_that_was_only_begun_is_made_again() {
    for begun in [&["bark.db"][..], &["bark.db", "bark.db-wal"]] {
        let (folder, path) = folder();
        for name in begun {
            fs::write(folder.path().join(name), "").unwrap();
            // Whoever made it may have let others read it.
            let open = fs::Permissions::from_mode(0o644);
            fs::set_permissions(folder.path().join(name), open).unwrap();
        }
        let mut store = Store::open(&path, &key()).await.unwrap();
        store
            .queue(from_ref(&message("one")), EXPIRY_MAX)
            .await
            .unwrap();
        private(&folder);
    }
}

/// For example a plain SQLite file, or a text someone put there.
#[tokio::test]
async fn a_file_that_is_not_ours_is_an_error_and_is_kept() {
    for content in [b"SQLite format 3\0 and more".repeat(400), b"hello".to_vec()] {
        let (folder, path) = folder();
        fs::write(&path, &content).unwrap();
        assert!(Store::open(&path, &key()).await.is_err());
        assert_eq!(files(&folder)["bark.db"], content);
    }
}

#[tokio::test]
async fn only_this_user_can_open_the_files() {
    let (folder, path) = folder();
    let mut store = Store::open(&path, &key()).await.unwrap();
    store
        .queue(from_ref(&message("one")), EXPIRY_MAX)
        .await
        .unwrap();
    private(&folder);
}

#[tokio::test]
async fn a_folder_that_is_missing_is_an_error_of_its_own() {
    let (folder, _) = folder();
    let path = folder.path().join("missing/bark.db");
    let error = Store::open(&path, &key()).await.err().unwrap();
    assert!(matches!(error, StoreError::Io(_)), "{error:?}");
}

fn private(folder: &TempDir) {
    for name in files(folder).into_keys() {
        let mode = fs::metadata(folder.path().join(&name)).unwrap().mode() & 0o777;
        assert_eq!(mode, 0o600, "{name}");
    }
}

const FIRST: &str = "CREATE TABLE first (a INTEGER)";
const SECOND: &str = "ALTER TABLE first ADD COLUMN b INTEGER; INSERT INTO first VALUES (1, 2)";

async fn open_with(path: &Path, migrations: &[&str]) -> Result<Store, StoreError> {
    Store::open_with(path, &key(), migrations).await
}

/// Neither step can run twice, and the second needs the first.
#[tokio::test]
async fn migrations_run_in_order_and_once() {
    let (_folder, path) = folder();
    open_with(&path, &[FIRST]).await.unwrap();
    for _ in 0..3 {
        open_with(&path, &[FIRST, SECOND]).await.unwrap();
    }
}

#[tokio::test]
async fn a_migration_that_fails_leaves_nothing_behind() {
    let (_folder, path) = folder();
    let broken =
        format!("{SECOND}; CREATE TABLE third (a INTEGER); INSERT INTO nowhere VALUES (1)");
    assert!(open_with(&path, &[FIRST, &broken]).await.is_err());
    let third = "CREATE TABLE third (a INTEGER)";
    open_with(&path, &[FIRST, SECOND, third]).await.unwrap();
}

#[tokio::test]
async fn a_database_from_a_newer_bark_is_refused() {
    let (folder, path) = folder();
    open_with(&path, &[FIRST, SECOND]).await.unwrap();
    let before = files(&folder);
    let error = open_with(&path, &[FIRST]).await.err().unwrap();
    assert!(
        matches!(error, StoreError::Newer { found: 2, known: 1 }),
        "{error:?}"
    );
    assert!(files(&folder) == before, "a file changed");
}

#[test]
fn a_key_is_kept_and_read_back_but_never_shown() {
    let key = StoreKey::generate();
    assert_ne!(key.as_bytes(), StoreKey::generate().as_bytes());
    assert_eq!(
        StoreKey::from_bytes(key.as_bytes()).as_bytes(),
        key.as_bytes()
    );
    assert_eq!(format!("{key:?}"), "StoreKey(hidden)");
}

/// Whoever has the key and the files could cut the log where the text was still there. The node was
/// killed, so the store was not closed.
#[tokio::test]
async fn a_text_that_was_deleted_is_not_in_an_older_part_of_the_log() {
    const HEADER: usize = 32;
    const FRAME: usize = 24 + 4096;
    let (folder, path) = folder();
    let mut store = Store::open(&path, &key()).await.unwrap();
    let (gone, waits) = (message("gone"), message("waits"));
    // The next one has nothing to do but to empty the log.
    store.sweep().await.unwrap();
    store.queue(from_ref(&gone), EXPIRY_MAX).await.unwrap();
    store.accepted(&here(), gone.message().id).await.unwrap();
    store.sweep().await.unwrap();
    store.queue(from_ref(&waits), EXPIRY_MAX).await.unwrap();

    let files = files(&folder);
    let log = &files["bark.db-wal"];
    let mut seen = 0;
    for end in (HEADER..=log.len()).step_by(FRAME) {
        let copied = tempfile::tempdir().unwrap();
        let copy = copied.path().join("bark.db");
        fs::write(&copy, &files["bark.db"]).unwrap();
        fs::write(copied.path().join("bark.db-wal"), &log[..end]).unwrap();
        let store = Store::open(&copy, &key()).await.unwrap();
        for found in store.queued(&here()).await.unwrap() {
            assert_ne!(
                found.text.as_str(),
                "gone",
                "after {end} of {} bytes",
                log.len()
            );
            seen += 1;
        }
    }
    assert!(seen > 0, "the cut logs can be read");
    drop(store);
}

/// Set for the program that the test below starts, which is this same file.
const SORTS: &str = "BARK_SORT_TEST_DATABASE";

/// Turso would write what it sorts to files of its own in the system's temporary folder, readable for
/// everyone and not encrypted. Here is no such folder, so each try is an error.
#[test]
fn nothing_is_written_outside_the_database() {
    let (folder, path) = folder();
    let ran = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "sorts_much", "--ignored", "--nocapture"])
        .env(SORTS, &path)
        .env("TMPDIR", folder.path().join("missing"))
        .output()
        .unwrap();
    assert!(ran.status.success(), "{ran:?}");
    // It was that program that ran.
    assert!(String::from_utf8_lossy(&ran.stdout).contains("sorted"));
    let files = fs::read_dir(folder.path()).unwrap();
    let mut files: Vec<_> = files.map(|file| file.unwrap().file_name()).collect();
    files.sort();
    assert_eq!(files, ["bark.db", "bark.db-wal"]);
}

/// More than Turso keeps in memory by itself.
#[tokio::test]
#[ignore = "a program for the test above"]
async fn sorts_much() {
    let path = std::env::var_os(SORTS).expect("only the test above starts this");
    let mut store = Store::open(Path::new(&path), &key()).await.unwrap();
    let web = store.enter(Path::new("/web"), None).await.unwrap();
    for _ in 0..60 {
        let message = message(&"hunter2 ".repeat(25_000));
        store.queue(from_ref(&message), EXPIRY_MAX).await.unwrap();
        let limits = Limits {
            message_bytes: 1_000_000,
            mailbox_messages: 100,
        };
        store.handed(&message, EXPIRY_MAX, &limits).await.unwrap();
    }
    store.offered(&here(), 16).await.unwrap();
    store.queued(&here()).await.unwrap();
    store.mailbox(&web, Part::ALL).await.unwrap();
    store.tracks(&here(), None, 100).await.unwrap();
    store.check(&here()).await.unwrap();
    store.sweep().await.unwrap();
    println!("\nsorted");
}
