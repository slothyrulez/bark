//! A file that becomes something else after the folder was walked, and before it is read.

use std::fs;
use std::os::unix::fs::symlink;
use std::path::Path;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};

use bark_files::{Fault, Folder, Rules, Seen};
use tempfile::TempDir;

/// `in/a/file`, which was walked, and `out/file`, which is nobody's business.
fn walked() -> (TempDir, Folder, Seen) {
    let place = tempfile::tempdir().unwrap();
    for (folder, text) in [("in/a", "public"), ("out", "secret")] {
        fs::create_dir_all(place.path().join(folder)).unwrap();
        fs::write(place.path().join(folder).join("file"), text).unwrap();
    }
    let folder = Folder::open(&place.path().join("in"), Rules::default()).unwrap();
    let mut files = folder.walk(&["a"]).unwrap().files;
    let file = files.pop().unwrap();
    (place, folder, file)
}

fn pipe(at: &Path) {
    assert!(Command::new("mkfifo").arg(at).status().unwrap().success());
}

#[track_caller]
fn then(change: impl FnOnce(&Path), fault: Fault, at: &str) {
    let (place, folder, file) = walked();
    change(place.path());
    let refusal = folder.hash(&file).unwrap_err();
    assert_eq!((refusal.fault(), refusal.at()), (fault, Some(at)));
}

#[test]
fn a_file_that_became_a_link_is_not_read() {
    let change = |place: &Path| {
        fs::remove_file(place.join("in/a/file")).unwrap();
        symlink("../../out/file", place.join("in/a/file")).unwrap();
    };
    then(change, Fault::Link, "a/file");
}

#[test]
fn nothing_is_read_through_a_folder_that_became_a_link() {
    let change = |place: &Path| {
        fs::rename(place.join("in/a"), place.join("in/b")).unwrap();
        symlink("../out", place.join("in/a")).unwrap();
    };
    then(change, Fault::Link, "a");
}

/// Whoever opens a pipe waits for the other end.
#[test]
fn a_file_that_became_a_pipe_holds_up_nobody() {
    let change = |place: &Path| {
        fs::remove_file(place.join("in/a/file")).unwrap();
        pipe(&place.join("in/a/file"));
    };
    then(change, Fault::Special, "a/file");
}

#[test]
fn a_file_that_became_a_folder_or_went_is_told() {
    let gone = |place: &Path| fs::remove_file(place.join("in/a/file")).unwrap();
    then(gone, Fault::Missing, "a/file");
    let folder = |place: &Path| {
        gone(place);
        fs::create_dir(place.join("in/a/file")).unwrap();
    };
    then(folder, Fault::Changed, "a/file");
}

#[test]
fn a_file_with_another_size_has_changed() {
    for text in ["publi", "public and more", ""] {
        let change = |place: &Path| fs::write(place.join("in/a/file"), text).unwrap();
        then(change, Fault::Changed, "a/file");
    }
}

/// It is the folder that was opened, also when another one is at its path.
#[test]
fn another_folder_at_the_same_path_is_not_read() {
    let (place, folder, file) = walked();
    fs::rename(place.path().join("in"), place.path().join("moved")).unwrap();
    fs::create_dir(place.path().join("in")).unwrap();
    fs::rename(place.path().join("out"), place.path().join("in/a")).unwrap();
    assert_eq!(
        folder.hash(&file).unwrap(),
        *blake3::hash(b"public").as_bytes()
    );
}

/// Ends the other thread also when a check fails: the test would wait for it for ever.
struct Ends<'a>(&'a AtomicBool);

impl Drop for Ends<'_> {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

/// Runs `look` again and again while each pair of paths changes places as fast as it can.
fn while_they_swap(place: &Path, pairs: &[(&str, &str)], mut look: impl FnMut()) {
    let done = AtomicBool::new(false);
    std::thread::scope(|scope| {
        scope.spawn(|| {
            let aside = place.join("aside");
            // Twice each, so that every pair begins with all in its place.
            let pairs = pairs.iter().flat_map(|pair| [pair, pair]).cycle();
            for (count, (one, other)) in pairs.enumerate() {
                if count % 2 == 0 && done.load(Ordering::Relaxed) {
                    break;
                }
                fs::rename(place.join(one), &aside).unwrap();
                fs::rename(place.join(other), place.join(one)).unwrap();
                fs::rename(&aside, place.join(other)).unwrap();
            }
        });
        let _ends = Ends(&done);
        (0..20_000).for_each(|_| look());
    });
}

#[test]
fn no_moment_lets_a_link_through() {
    let (place, folder, file) = walked();
    symlink("../../out/file", place.path().join("link")).unwrap();
    symlink("../out", place.path().join("folder-link")).unwrap();
    let public = *blake3::hash(b"public").as_bytes();
    let (mut read, mut refused) = (0, 0);
    let pairs = [("in/a/file", "link"), ("in/a", "folder-link")];
    while_they_swap(place.path(), &pairs, || {
        match folder.hash(&file) {
            Ok(hash) => {
                read += 1;
                assert_eq!(hash, public);
            }
            Err(_) => refused += 1,
        }
        if let Ok(listed) = folder.list(&["a"]) {
            assert!(listed.files.iter().all(|file| file.hash == public));
        }
    });
    // Otherwise nothing was raced.
    assert!(read > 0 && refused > 0, "{read} read, {refused} refused");
}

/// It is the folder that was opened that must not be bark's own, and not the one that is at its path a moment later.
#[test]
fn no_moment_lets_a_folder_of_bark_through() {
    let place = tempfile::tempdir().unwrap();
    for folder in ["work", "own/below"] {
        fs::create_dir_all(place.path().join(folder)).unwrap();
    }
    for file in ["own/key", "own/below/key"] {
        fs::write(place.path().join(file), "secret").unwrap();
    }
    symlink("own", place.path().join("link")).unwrap();
    symlink("own/below", place.path().join("below")).unwrap();
    let mut opened = 0;
    let pairs = [("work", "link"), ("work", "below")];
    while_they_swap(place.path(), &pairs, || {
        let rules = Rules {
            own: vec![place.path().join("own")],
            ..Rules::default()
        };
        if let Ok(folder) = Folder::open(&place.path().join("work"), rules) {
            opened += 1;
            assert!(folder.list(&["key"]).is_err());
        }
    });
    assert!(opened > 0);
}

/// Somebody may write on and on to it.
#[test]
fn a_file_is_not_read_much_further_than_it_was_long() {
    let place = tempfile::tempdir().unwrap();
    let file = fs::File::create(place.path().join("file")).unwrap();
    // No disk holds that much, and nobody reads it in the time of a test.
    file.set_len(1 << 42).unwrap();
    let folder = Folder::open(place.path(), Rules::default()).unwrap();
    let seen = Seen {
        name: "file".parse().unwrap(),
        bytes: 5,
    };
    assert_eq!(folder.hash(&seen).unwrap_err().fault(), Fault::Changed);
}

/// Without an end, if it does.
#[test]
fn no_moment_lets_a_pipe_hold_it_up() {
    let (place, folder, file) = walked();
    pipe(&place.path().join("pipe"));
    let (mut read, mut refused) = (0, 0);
    while_they_swap(place.path(), &[("in/a/file", "pipe")], || {
        match folder.hash(&file) {
            Ok(_) => read += 1,
            Err(_) => refused += 1,
        }
    });
    assert!(read > 0 && refused > 0, "{read} read, {refused} refused");
}
