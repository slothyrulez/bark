//! How a setup changes a file of an agent program, which that program or its user may write at the same time.

use std::fs;
use std::os::unix::fs::{PermissionsExt as _, symlink};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};

use bark_client::setup::{Before, can_put, change, put};
use tempfile::TempDir;

const MOST: u64 = 1000;

fn settings(text: &str) -> (TempDir, PathBuf) {
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("settings.json");
    fs::write(&file, text).unwrap();
    (folder, file)
}

fn text(had: Option<&[u8]>) -> String {
    String::from_utf8(had.unwrap().into()).unwrap()
}

/// Only this file is there, with this text.
#[track_caller]
fn is(folder: &TempDir, holds: &str) {
    let files: Vec<_> = fs::read_dir(folder.path()).unwrap().collect();
    assert_eq!(files.len(), 1, "{files:?}");
    let file = files[0].as_ref().unwrap().path();
    assert_eq!(fs::read_to_string(file).unwrap(), holds);
}

#[test]
fn it_changes_the_file_and_keeps_its_mode() {
    let (folder, file) = settings("old");
    fs::set_permissions(&file, fs::Permissions::from_mode(0o640)).unwrap();
    let made = change(&file, MOST, |had| Ok(Some((text(had) + ", new", 7))));
    assert_eq!(made, Ok(Some(7)));
    is(&folder, "old, new");
    let mode = fs::metadata(&file).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o640);
}

#[test]
fn a_file_that_is_not_there_is_made_for_its_user_alone() {
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("settings.json");
    let made = change(&file, MOST, |had| {
        assert_eq!(had, None);
        Ok(Some(("new".into(), ())))
    });
    assert_eq!(made, Ok(Some(())));
    is(&folder, "new");
    let mode = fs::metadata(&file).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
}

#[test]
fn where_nothing_is_to_change_or_it_may_not_the_file_stays() {
    let (folder, file) = settings("old");
    assert_eq!(change::<()>(&file, MOST, |_| Ok(None)), Ok(None));
    let refused = change::<()>(&file, MOST, |_| Err("no".into()));
    assert_eq!(refused, Err("no".into()));
    is(&folder, "old");
    let long = change::<()>(&file, 2, |_| unreachable!());
    assert_eq!(long, Err(format!("{} is too long", file.display())));
}

/// Its caller may keep something for each try, such as a copy of the file, and that goes when the try was for nothing.
#[test]
fn what_somebody_saves_meanwhile_is_what_it_changes() {
    let (folder, file) = settings("old");
    let dropped = AtomicBool::new(false);
    struct Kept<'a>(&'a AtomicBool, u32);
    impl Drop for Kept<'_> {
        fn drop(&mut self) {
            self.0.store(true, Ordering::Relaxed);
        }
    }
    let mut tries = 0;
    let made = change(&file, MOST, |had| {
        tries += 1;
        if tries == 1 {
            fs::write(&file, "theirs").unwrap();
        } else {
            assert!(dropped.swap(false, Ordering::Relaxed));
        }
        Ok(Some((text(had) + ", new", Kept(&dropped, tries))))
    });
    let made = made.unwrap().unwrap();
    assert_eq!((made.1, dropped.load(Ordering::Relaxed)), (2, false));
    is(&folder, "theirs, new");
}

/// Also when it is there only now, or not any more.
#[test]
fn a_file_that_comes_or_goes_meanwhile_is_seen() {
    let (folder, file) = settings("old");
    let mut seen = Vec::new();
    let made = change(&file, MOST, |had| {
        seen.push(had.map(<[u8]>::to_vec));
        match seen.len() {
            1 => fs::remove_file(&file).unwrap(),
            2 => fs::write(&file, "again").unwrap(),
            _ => {}
        }
        Ok(Some(("new".into(), ())))
    });
    assert_eq!(made, Ok(Some(())));
    assert_eq!(seen, [Some(b"old".to_vec()), None, Some(b"again".to_vec())]);
    is(&folder, "new");
}

#[test]
fn when_somebody_keeps_changing_it_it_gives_up() {
    let (folder, file) = settings("0");
    let mut tries = 0;
    let made = change(&file, MOST, |_| {
        tries += 1;
        fs::write(&file, tries.to_string()).unwrap();
        Ok(Some(("new".into(), ())))
    });
    let why = format!("somebody keeps changing {}", file.display());
    assert_eq!(made, Err(why));
    is(&folder, "3");
}

/// The new text is on the disk when it looks for the last time, so hardly any time is left in which something gets lost.
/// Somebody saves here as soon as there is a new file. When it looked before that, each of these was lost.
#[test]
fn it_looks_only_when_all_but_the_name_is_done() {
    // Long, so that writing it takes a while on every disk.
    let new = "new ".repeat(2_000_000);
    let mut lost = 0;
    for _ in 0..20 {
        let (folder, file) = settings("old");
        let is_over = AtomicBool::new(false);
        std::thread::scope(|scope| {
            scope.spawn(|| {
                while !is_over.load(Ordering::Relaxed) {
                    if fs::read_dir(folder.path()).unwrap().count() > 1 {
                        fs::write(&file, "theirs").unwrap();
                        return;
                    }
                }
            });
            change(&file, MOST, |had| Ok(Some((text(had) + &new, ())))).unwrap();
            is_over.store(true, Ordering::Relaxed);
        });
        let holds = fs::read_to_string(&file).unwrap();
        lost += u32::from(!holds.contains("theirs"));
    }
    // Not none: on a busy computer that thread may stand still between its look and its writing.
    assert!(lost < 10, "{lost} of 20");
}

#[test]
fn a_link_to_nothing_is_no_file_that_is_missing() {
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("settings.json");
    symlink("nowhere", &file).unwrap();
    let made = change::<()>(&file, MOST, |_| unreachable!());
    assert!(made.unwrap_err().contains("cannot be read"));
}

/// A run that was ended may have left a file with the number of this one, and somebody may have put a link there.
#[test]
fn what_lies_at_the_name_of_the_new_file_is_left_alone() {
    let (folder, file) = settings("old");
    let taken = format!("{}.bark-new.{}", file.display(), std::process::id());
    let elsewhere = folder.path().join("elsewhere");
    symlink(&elsewhere, &taken).unwrap();
    fs::write(format!("{taken}.1"), "left").unwrap();
    can_put(&file).unwrap();
    put(&file, "new", 0o600).unwrap();
    assert_eq!(fs::read_to_string(&file).unwrap(), "new");
    assert_eq!(fs::read_to_string(format!("{taken}.1")).unwrap(), "left");
    assert!(fs::symlink_metadata(&taken).unwrap().is_symlink());
    assert!(!elsewhere.exists());
    assert_eq!(fs::read_dir(folder.path()).unwrap().count(), 3);
}

#[test]
fn the_copy_from_before_is_there_only_when_the_change_is_done() {
    let (folder, file) = settings("old");
    fs::set_permissions(&file, fs::Permissions::from_mode(0o640)).unwrap();
    let copy = folder.path().join("settings.json.before-bark");
    drop(Before::of(copy.clone(), &file, b"old").unwrap());
    is(&folder, "old");

    let before = Before::of(copy.clone(), &file, b"old").unwrap();
    assert!(!copy.exists());
    before.stays();
    assert_eq!(fs::read_to_string(&copy).unwrap(), "old");
    let mode = fs::metadata(&copy).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o640);
    assert_eq!(fs::read_dir(folder.path()).unwrap().count(), 2);
}

/// Another one may have made its copy since, and that one is older. A link to nothing is no copy.
#[test]
fn the_copy_from_before_never_goes_over_a_file() {
    let (folder, file) = settings("old");
    let copy = folder.path().join("settings.json.before-bark");
    let before = Before::of(copy.clone(), &file, b"old").unwrap();
    fs::write(&copy, "older").unwrap();
    before.stays();
    assert_eq!(fs::read_to_string(&copy).unwrap(), "older");
    assert_eq!(fs::read_dir(folder.path()).unwrap().count(), 2);

    fs::remove_file(&copy).unwrap();
    let elsewhere = folder.path().join("elsewhere");
    symlink(&elsewhere, &copy).unwrap();
    let before = Before::of(copy.clone(), &file, b"old").unwrap();
    before.stays();
    assert!(!fs::symlink_metadata(&copy).unwrap().is_symlink());
    assert_eq!(fs::read_to_string(&copy).unwrap(), "old");
    assert!(!elsewhere.exists());
    assert_eq!(fs::read_dir(folder.path()).unwrap().count(), 2);
}
