//! How a setup replaces a file of an agent program, which that program or its user may write at the same time.

use std::fs;
use std::os::unix::fs::PermissionsExt as _;

use bark_client::setup::put_if;

/// The new text is on the disk already when it looks for the last time, so that only the look itself is between that and the
/// new file.
#[test]
fn it_looks_when_all_is_written_and_only_the_name_is_missing() {
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("settings.json");
    fs::write(&file, "old").unwrap();
    let mut seen = Vec::new();
    put_if(&file, "new", 0o640, || {
        for it in fs::read_dir(folder.path()).unwrap() {
            seen.push(fs::read_to_string(it.unwrap().path()).unwrap());
        }
        Ok(())
    })
    .unwrap();
    seen.sort();
    assert_eq!(seen, ["new", "old"]);
    assert_eq!(fs::read_to_string(&file).unwrap(), "new");
    let mode = fs::metadata(&file).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o640);
    assert_eq!(fs::read_dir(folder.path()).unwrap().count(), 1);
}

#[test]
fn what_somebody_saved_meanwhile_stays() {
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("settings.json");
    fs::write(&file, "old").unwrap();
    let put = put_if(&file, "new", 0o600, || {
        fs::write(&file, "theirs").unwrap();
        Err("somebody has changed it".into())
    });
    assert_eq!(put, Err("somebody has changed it".into()));
    assert_eq!(fs::read_to_string(&file).unwrap(), "theirs");
    assert_eq!(fs::read_dir(folder.path()).unwrap().count(), 1);
}
