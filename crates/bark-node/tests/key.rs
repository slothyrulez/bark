use std::fs::{self, Permissions};
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::Path;

use bark_node::{Folders, KeyError, link_secret, signing_key, store_key};
use bark_store::Store;
use tempfile::TempDir;

fn folders() -> (TempDir, Folders) {
    let root = tempfile::tempdir().unwrap();
    let folders = Folders {
        config: root.path().join("config"),
        data: root.path().join("data"),
        runtime: root.path().join("run"),
    };
    folders.prepare().unwrap();
    (root, folders)
}

/// A folder as systemd hands it to a service, with one opened credential in it.
fn credentials(root: &TempDir, key: &[u8]) -> std::path::PathBuf {
    let folder = root.path().join("credentials");
    fs::create_dir(&folder).unwrap();
    fs::write(folder.join("bark-key"), key).unwrap();
    folder
}

fn names(folder: &Path) -> Vec<String> {
    let entries = fs::read_dir(folder).unwrap();
    entries
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect()
}

#[test]
fn the_first_start_makes_a_private_key_apart_from_the_database() {
    let (_root, folders) = folders();
    let key = store_key(&folders, None).unwrap();
    assert_eq!(names(&folders.config), ["store.key"]);
    assert!(names(&folders.data).is_empty());
    let file = folders.config.join("store.key");
    assert_eq!(fs::read(&file).unwrap(), key.as_bytes());
    assert_eq!(fs::metadata(&file).unwrap().mode() & 0o777, 0o600);

    let again = store_key(&folders, None).unwrap();
    assert_eq!(again.as_bytes(), key.as_bytes());
}

#[test]
fn a_key_from_systemd_wins_and_no_file_is_made() {
    let (root, folders) = folders();
    let given = credentials(&root, &[9; 32]);
    let key = store_key(&folders, Some(&given)).unwrap();
    assert_eq!(key.as_bytes(), &[9; 32]);
    assert!(names(&folders.config).is_empty());

    store_key(&folders, None).unwrap();
    let key = store_key(&folders, Some(&given)).unwrap();
    assert_eq!(key.as_bytes(), &[9; 32]);
}

/// Other credentials of the service are not ours.
#[test]
fn without_our_credential_the_file_is_used() {
    let (root, folders) = folders();
    let file = store_key(&folders, None).unwrap();
    let key = store_key(&folders, Some(root.path())).unwrap();
    assert_eq!(key.as_bytes(), file.as_bytes());
}

/// A new key would not open it, and a new database would hide that the old one is lost.
#[tokio::test]
async fn a_database_without_its_key_is_an_error_and_is_kept() {
    let (_root, folders) = folders();
    let key = store_key(&folders, None).unwrap();
    drop(Store::open(&folders.database(), &key).await.unwrap());
    let before = fs::read(folders.database()).unwrap();
    fs::remove_file(folders.config.join("store.key")).unwrap();

    let error = store_key(&folders, None).unwrap_err();
    assert!(matches!(error, KeyError::Lost { .. }), "{error}");
    assert!(error.to_string().contains("store.key"), "{error}");
    assert!(names(&folders.config).is_empty(), "no new key");
    assert_eq!(fs::read(folders.database()).unwrap(), before);
}

/// The second file may hold messages too, also when the first is gone.
#[tokio::test]
async fn half_a_database_without_its_key_is_an_error_too() {
    let (_root, folders) = folders();
    let key = store_key(&folders, None).unwrap();
    drop(Store::open(&folders.database(), &key).await.unwrap());
    fs::remove_file(folders.database()).unwrap();
    fs::remove_file(folders.config.join("store.key")).unwrap();
    assert!(matches!(
        store_key(&folders, None),
        Err(KeyError::Lost { .. })
    ));
}

#[test]
fn a_key_of_the_wrong_length_is_an_error_and_is_kept() {
    for length in [0, 31, 33] {
        let (root, folders) = folders();
        let given = credentials(&root, &vec![9; length]);
        let error = store_key(&folders, Some(&given)).unwrap_err();
        assert!(matches!(error, KeyError::Damaged(_)), "{length}: {error}");

        let file = folders.config.join("store.key");
        fs::write(&file, vec![9; length]).unwrap();
        fs::set_permissions(&file, Permissions::from_mode(0o600)).unwrap();
        let error = store_key(&folders, None).unwrap_err();
        assert!(
            matches!(&error, KeyError::Damaged(path) if *path == file),
            "{length}: {error}"
        );
        assert_eq!(fs::read(&file).unwrap().len(), length);
    }
}

#[test]
fn a_key_that_others_can_read_is_refused() {
    let (_root, folders) = folders();
    store_key(&folders, None).unwrap();
    let file = folders.config.join("store.key");
    fs::set_permissions(&file, Permissions::from_mode(0o640)).unwrap();
    assert!(matches!(
        store_key(&folders, None),
        Err(KeyError::Io { .. })
    ));
}

/// The process ended while it wrote its first key. Nothing was encrypted with it yet.
#[test]
fn a_key_that_was_half_written_is_made_again() {
    let (_root, folders) = folders();
    let half = folders.config.join("store.key.new");
    fs::write(&half, [1; 40]).unwrap();
    fs::set_permissions(&half, Permissions::from_mode(0o600)).unwrap();
    store_key(&folders, None).unwrap();
    assert_eq!(names(&folders.config), ["store.key"]);
    store_key(&folders, None).unwrap();
}

/// Messages already stored are signed with it, and paired machines know this one by it.
#[tokio::test]
async fn the_signing_key_is_kept_like_the_key_of_the_database() {
    let (root, folders) = folders();
    let key = store_key(&folders, None).unwrap();
    let signing = signing_key(&folders, None).unwrap();
    let file = folders.config.join("signing.key");
    assert_eq!(fs::read(&file).unwrap(), signing.to_bytes().as_slice());
    assert_ne!(fs::read(&file).unwrap(), key.as_bytes());
    assert_eq!(fs::metadata(&file).unwrap().mode() & 0o777, 0o600);
    let again = signing_key(&folders, None).unwrap();
    assert_eq!(again.machine_key(), signing.machine_key());

    let given = credentials(&root, &[9; 32]);
    fs::write(given.join("bark-signing-key"), [8; 32]).unwrap();
    let given = signing_key(&folders, Some(&given)).unwrap();
    assert_eq!(given.to_bytes().as_slice(), [8; 32]);

    drop(Store::open(&folders.database(), &key).await.unwrap());
    fs::remove_file(&file).unwrap();
    let error = signing_key(&folders, None).unwrap_err();
    assert!(matches!(error, KeyError::Lost { .. }), "{error}");
    assert!(error.to_string().contains("signing.key"), "{error}");
}

/// Every database from before there was a link.
#[tokio::test]
async fn the_key_of_the_link_may_come_later_than_the_database() {
    let (root, folders) = folders();
    let key = store_key(&folders, None).unwrap();
    drop(Store::open(&folders.database(), &key).await.unwrap());
    let link = link_secret(&folders, None, false).unwrap();
    let file = folders.config.join("link.key");
    assert_eq!(fs::read(&file).unwrap(), *link.to_bytes());
    assert_eq!(fs::metadata(&file).unwrap().mode() & 0o777, 0o600);
    for is_paired in [false, true] {
        let again = link_secret(&folders, None, is_paired).unwrap();
        assert_eq!(again.key(), link.key());
    }

    let given = credentials(&root, &[9; 32]);
    let other = link_secret(&folders, Some(&given), true).unwrap();
    assert_eq!(other.key(), link.key(), "that is the key of the database");
    fs::write(given.join("bark-link-key"), [8; 32]).unwrap();
    let other = link_secret(&folders, Some(&given), true).unwrap();
    assert_eq!(*other.to_bytes(), [8; 32]);
}

/// The other machines let only the old one in.
#[test]
fn a_paired_machine_gets_no_new_key_for_the_link() {
    let (_root, folders) = folders();
    let error = link_secret(&folders, None, true).unwrap_err();
    assert!(matches!(error, KeyError::LostLink { .. }), "{error}");
    assert!(error.to_string().contains("link.key"), "{error}");
    assert!(names(&folders.config).is_empty());
}
