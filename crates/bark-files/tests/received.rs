//! Files that arrive: whole or not at all.

use std::collections::BTreeMap;
use std::fs;
use std::io::{self, Read};
use std::os::unix::fs::{PermissionsExt as _, symlink};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use bark_files::{Fault, FileName, Folder, Found, Limits, Received, Refusal, Rules, Taking};
use bark_proto::MessageId;
use tempfile::TempDir;

const LIMITS: Limits = Limits {
    files: 100,
    bytes: 100_000_000,
    names: 10_000,
};

fn found(name: &str, text: &[u8]) -> Found {
    Found {
        name: name.parse().unwrap(),
        bytes: text.len() as u64,
        hash: *blake3::hash(text).as_bytes(),
    }
}

/// Three files, each with its own name in it.
fn offer() -> Vec<Found> {
    let names = ["a", "b/c", "b/d/e"];
    names.map(|name| found(name, name.as_bytes())).to_vec()
}

struct Place {
    _temporary: TempDir,
    root: PathBuf,
    halves: PathBuf,
    received: Received,
    id: MessageId,
}

fn place() -> Place {
    let temporary = tempfile::tempdir().unwrap();
    let data = temporary.path().canonicalize().unwrap();
    let (root, halves) = (data.join("files"), data.join("half"));
    Place {
        received: Received::open(&root, &halves).unwrap(),
        _temporary: temporary,
        root,
        halves,
        id: MessageId::random(),
    }
}

impl Place {
    fn begin(&self, files: Vec<Found>) -> Result<Taking, Refusal> {
        self.received.begin(&self.id, files, &LIMITS, 0)
    }

    fn whole(&self) -> PathBuf {
        self.root.join(self.id.to_string())
    }

    fn half(&self) -> PathBuf {
        self.halves.join(self.id.to_string())
    }
}

fn name(text: &str) -> FileName {
    text.parse().unwrap()
}

fn missing(taking: &Taking) -> Vec<String> {
    let names = taking.missing().map(|file| file.name.as_str().to_owned());
    names.collect()
}

/// Puts all that is missing of `offer`.
fn put_all(taking: &mut Taking) {
    for file in missing(taking) {
        taking.put(&name(&file), file.as_bytes()).unwrap();
    }
}

/// All files below a folder and what is in them.
fn tree(root: &Path) -> BTreeMap<String, Vec<u8>> {
    let mut files = BTreeMap::new();
    let mut folders = vec![root.to_owned()];
    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                folders.push(path);
            } else {
                let name = path
                    .strip_prefix(root)
                    .unwrap()
                    .to_str()
                    .unwrap()
                    .to_owned();
                files.insert(name, fs::read(path).unwrap());
            }
        }
    }
    files
}

fn offered() -> BTreeMap<String, Vec<u8>> {
    let files = offer()
        .into_iter()
        .map(|file| file.name.as_str().to_owned());
    files
        .map(|name| (name.clone(), name.into_bytes()))
        .collect()
}

#[track_caller]
fn refused<T>(result: Result<T, Refusal>, fault: Fault, at: Option<&str>) {
    let refusal = result.err().expect("a refusal");
    assert_eq!((refusal.fault(), refusal.at()), (fault, at));
}

#[test]
fn a_message_is_there_when_all_its_files_are_and_not_before() {
    let place = place();
    let mut taking = place.begin(offer()).unwrap();
    assert_eq!(missing(&taking), ["a", "b/c", "b/d/e"]);
    for file in ["b/d/e", "a", "b/c"] {
        assert!(!place.whole().exists());
        taking.put(&name(file), file.as_bytes()).unwrap();
    }
    assert!(missing(&taking).is_empty());
    assert!(!place.whole().exists());
    assert_eq!(taking.finish().unwrap(), place.whole());
    assert_eq!(tree(&place.whole()), offered());
    assert!(!place.half().exists());
}

/// Agents may read all that is in there without a question.
#[test]
fn nothing_is_in_the_folder_before_it_is_whole() {
    let place = place();
    let mut taking = place.begin(offer()).unwrap();
    put_all(&mut taking);
    drop(taking);
    assert_eq!(fs::read_dir(&place.root).unwrap().count(), 0);
    assert_eq!(tree(&place.half()), offered());
}

/// The rule that lets an agent read there compares the paths as they are, and follows no link.
#[test]
fn the_folder_of_a_message_is_told_without_links() {
    let place = place();
    let link = place.halves.with_file_name("link");
    symlink(&place.root, &link).unwrap();
    let received = Received::open(&link, &place.halves).unwrap();
    let mut taking = received.begin(&place.id, offer(), &LIMITS, 0).unwrap();
    put_all(&mut taking);
    assert_eq!(taking.finish().unwrap(), place.whole());
}

#[test]
fn only_the_user_may_read_what_arrived() {
    let place = place();
    fs::set_permissions(&place.root, fs::Permissions::from_mode(0o755)).unwrap();
    let received = Received::open(&place.root, &place.halves).unwrap();
    let mut taking = received.begin(&place.id, offer(), &LIMITS, 0).unwrap();
    put_all(&mut taking);
    let whole = taking.finish().unwrap();
    let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o7777;
    for folder in [
        &place.root,
        &whole,
        &whole.join("b"),
        &whole.join("b/d"),
        &place.halves,
    ] {
        assert_eq!(mode(folder), 0o700);
    }
    for file in ["a", "b/c", "b/d/e"] {
        assert_eq!(mode(&whole.join(file)), 0o600);
    }
}

#[test]
fn a_message_that_is_not_whole_is_not_put_in_its_place() {
    let place = place();
    let mut taking = place.begin(offer()).unwrap();
    taking.put(&name("a"), &b"a"[..]).unwrap();
    refused(taking.finish(), Fault::Missing, Some("b/c"));
    assert!(!place.whole().exists());
}

#[test]
fn another_file_than_the_one_that_was_offered_is_not_taken() {
    let place = place();
    let mut taking = place.begin(offer()).unwrap();
    for other in ["b/d", "b/d/", "b/d/f", ""] {
        refused(
            taking.put(&name("b/c"), other.as_bytes()),
            Fault::Different,
            Some("b/c"),
        );
        assert!(!place.half().join("b/c").exists());
    }
    // Whoever sends more is not read to the end, and does not fill the disk.
    let mut more = io::repeat(b'a').take(10_000_000);
    refused(
        taking.put(&name("a"), &mut more),
        Fault::Different,
        Some("a"),
    );
    assert!(more.limit() > 9_000_000, "{} left", more.limit());
    assert_eq!(missing(&taking), ["a", "b/c", "b/d/e"]);
    // And then the right ones.
    put_all(&mut taking);
    taking.finish().unwrap();
    assert_eq!(tree(&place.whole()), offered());
}

struct Breaks(usize);

impl Read for Breaks {
    fn read(&mut self, piece: &mut [u8]) -> io::Result<usize> {
        self.0 += 1;
        match self.0 {
            1 => Err(io::ErrorKind::Interrupted.into()),
            2 => {
                piece[0] = b'b';
                Ok(1)
            }
            _ => Err(io::ErrorKind::ConnectionReset.into()),
        }
    }
}

#[test]
fn what_stops_in_the_middle_leaves_nothing() {
    let place = place();
    let mut taking = place.begin(offer()).unwrap();
    let broken = Fault::Unreadable(io::ErrorKind::ConnectionReset);
    refused(taking.put(&name("b/c"), Breaks(0)), broken, Some("b/c"));
    assert!(tree(&place.half()).is_empty());
}

#[test]
fn nothing_is_written_over_and_nothing_else_is_taken() {
    let place = place();
    let mut taking = place.begin(offer()).unwrap();
    taking.put(&name("a"), &b"a"[..]).unwrap();
    refused(taking.put(&name("a"), &b"a"[..]), Fault::Taken, Some("a"));
    refused(taking.put(&name("x"), &b"x"[..]), Fault::Missing, Some("x"));
    // Somebody was faster.
    fs::create_dir(place.half().join("b")).unwrap();
    fs::write(place.half().join("b/c"), "other").unwrap();
    refused(
        taking.put(&name("b/c"), &b"b/c"[..]),
        Fault::Taken,
        Some("b/c"),
    );
    assert_eq!(fs::read(place.half().join("b/c")).unwrap(), b"other");
}

/// A Mac takes both ways to write `é` for one name, and only the disk knows it.
#[test]
#[cfg(target_os = "macos")]
fn a_file_that_is_there_under_another_spelling_is_not_written_over() {
    let place = place();
    let (one, other) = ("\u{e9}", "e\u{301}");
    let mut taking = place
        .begin(vec![found(one, b"1"), found(other, b"2")])
        .unwrap();
    taking.put(&name(one), &b"1"[..]).unwrap();
    refused(
        taking.put(&name(other), &b"2"[..]),
        Fault::Taken,
        Some(other),
    );
}

#[test]
fn nothing_is_made_for_an_offer_that_is_refused() {
    let place = place();
    let small = Limits {
        files: 2,
        bytes: 5,
        names: 100,
    };
    let begin = |files, limits| place.received.begin(&place.id, files, limits, 0);
    refused(
        begin(offer(), &small),
        Fault::TooMany { most: 2 },
        Some("b/d/e"),
    );
    let large = vec![found("a", b"123456")];
    refused(begin(large, &small), Fault::TooLarge { most: 5 }, Some("a"));
    let same = vec![found("a", b"1"), found("A", b"2")];
    refused(begin(same, &LIMITS), Fault::Same, Some("A"));
    refused(begin(Vec::new(), &LIMITS), Fault::Nothing, None);
    let lie = Found {
        bytes: 1 << 60,
        ..found("a", b"")
    };
    refused(
        begin(vec![lie], &LIMITS),
        Fault::TooLarge { most: LIMITS.bytes },
        Some("a"),
    );
    assert!(!place.half().exists() && !place.whole().exists());
}

#[test]
fn the_disk_keeps_some_room() {
    let place = place();
    let begin = |leave| place.received.begin(&place.id, offer(), &LIMITS, leave);
    refused(begin(u64::MAX), Fault::NoRoom, None);
    refused(begin(1 << 60), Fault::NoRoom, None);
    assert!(!place.half().exists());
    // What is there already needs no room.
    let mut taking = begin(0).unwrap();
    put_all(&mut taking);
    drop(taking);
    assert!(begin(1 << 60).unwrap().missing().next().is_none());
}

#[test]
fn it_goes_on_after_a_stop_with_what_is_whole() {
    let place = place();
    let mut taking = place.begin(offer()).unwrap();
    put_all(&mut taking);
    drop(taking);
    assert_eq!(place.received.halves().unwrap(), [place.id]);
    // One of the same size, one that is not whole.
    fs::write(place.half().join("a"), "x").unwrap();
    fs::write(place.half().join("b/d/e"), "b/").unwrap();
    let mut taking = place.begin(offer()).unwrap();
    assert_eq!(missing(&taking), ["a", "b/d/e"]);
    put_all(&mut taking);
    taking.finish().unwrap();
    assert_eq!(tree(&place.whole()), offered());
    assert!(place.received.halves().unwrap().is_empty());
}

/// The user may have set the limits higher than they are at first, and the folders count for nothing.
#[test]
fn it_goes_on_with_a_large_offer_too() {
    let place = place();
    let files: Vec<_> = (0..1_100)
        .map(|n| found(&format!("{n}/a/b/c/d/e/f/g/h/i"), b""))
        .collect();
    let limits = Limits {
        files: 1_100,
        bytes: 0,
        names: 100_000,
    };
    let begin = || {
        place
            .received
            .begin(&place.id, files.clone(), &limits, 0)
            .unwrap()
    };
    let mut taking = begin();
    for file in &files[1..] {
        taking.put(&file.name, io::empty()).unwrap();
    }
    drop(taking);
    assert_eq!(missing(&begin()), ["0/a/b/c/d/e/f/g/h/i"]);
}

/// What is in the folder of a message is what was offered, and nothing more.
#[test]
fn what_was_not_offered_does_not_arrive() {
    let outside = tempfile::tempdir().unwrap();
    fs::write(outside.path().join("c"), "b/c").unwrap();
    let extras: [&dyn Fn(&Path); 5] = [
        &|half| fs::write(half.join("extra"), "").unwrap(),
        &|half| fs::create_dir_all(half.join("empty/too")).unwrap(),
        &|half| fs::write(half.join("b/new\nline"), "").unwrap(),
        &|half| {
            // The right file, but somewhere else.
            fs::remove_file(half.join("b/c")).unwrap();
            symlink(outside.path().join("c"), half.join("b/c")).unwrap();
        },
        &|half| {
            fs::remove_dir_all(half).unwrap();
            symlink(outside.path(), half).unwrap();
        },
    ];
    for (count, extra) in extras.iter().enumerate() {
        let place = place();
        let mut taking = place.begin(offer()).unwrap();
        put_all(&mut taking);
        drop(taking);
        extra(&place.half());
        let mut taking = place.begin(offer()).unwrap();
        put_all(&mut taking);
        taking.finish().unwrap();
        assert_eq!(tree(&place.whole()), offered(), "{count}");
        assert!(!place.whole().join("empty").exists());
        assert!(!place.whole().is_symlink() && !place.whole().join("b/c").is_symlink());
        assert_eq!(fs::read(outside.path().join("c")).unwrap(), b"b/c");
    }
}

/// The node stopped after the files were in their place, and before it knew of the message.
#[test]
fn a_message_that_is_in_its_place_is_not_taken_again() {
    let place = place();
    let mut taking = place.begin(offer()).unwrap();
    put_all(&mut taking);
    taking.finish().unwrap();
    let again = place.begin(offer()).unwrap();
    assert!(again.missing().next().is_none());
    assert_eq!(again.finish().unwrap(), place.whole());
    assert_eq!(tree(&place.whole()), offered());
    // The session may have worked in it. Then it is not ours to judge or to delete.
    for change in ["a", "new"] {
        fs::write(place.whole().join(change), "mine").unwrap();
        refused(place.begin(offer()), Fault::Taken, None);
        assert_eq!(fs::read(place.whole().join(change)).unwrap(), b"mine");
        fs::write(place.whole().join("a"), "a").unwrap();
    }
}

#[test]
fn the_files_of_one_message_can_be_deleted() {
    let place = place();
    let mut taking = place.begin(offer()).unwrap();
    put_all(&mut taking);
    taking.finish().unwrap();
    let other = MessageId::random();
    drop(place.received.begin(&other, offer(), &LIMITS, 0).unwrap());
    let third = MessageId::random();
    place.received.remove(&third).unwrap();
    assert_eq!(place.received.halves().unwrap(), [other]);
    assert!(place.whole().exists());
    place.received.remove(&other).unwrap();
    assert!(place.received.halves().unwrap().is_empty());
    assert!(place.whole().exists());
    place.received.remove(&place.id).unwrap();
    assert!(!place.whole().exists());
}

/// Files are written beside the thread of the messages.
#[test]
fn it_can_go_on_in_another_thread() {
    let place = place();
    let mut taking = place.begin(offer()).unwrap();
    let there = std::thread::spawn(move || {
        put_all(&mut taking);
        taking
    });
    assert_eq!(there.join().unwrap().finish().unwrap(), place.whole());
    assert_eq!(tree(&place.whole()), offered());
}

/// What is not sent at first is for those who send. Whoever has other rules may offer it.
#[test]
fn hidden_files_and_folders_arrive_like_all_others() {
    let place = place();
    let files = || {
        [".a", ".b/c", "d/.e/.f"]
            .map(|name| found(name, name.as_bytes()))
            .to_vec()
    };
    let mut taking = place.begin(files()).unwrap();
    put_all(&mut taking);
    drop(taking);
    let taking = place.begin(files()).unwrap();
    assert!(missing(&taking).is_empty(), "{:?}", missing(&taking));
    taking.finish().unwrap();
    assert!(place.begin(files()).unwrap().missing().next().is_none());
}

/// Nobody can tell then what is there, so it is not said to be gone.
#[test]
fn a_folder_that_cannot_be_looked_at_is_a_fault() {
    let place = place();
    let set = |mode| fs::set_permissions(&place.root, fs::Permissions::from_mode(mode)).unwrap();
    set(0o000);
    let root = fs::read_dir(&place.root).is_ok();
    let begun = place.begin(offer()).map(drop);
    let removed = place.received.remove(&place.id);
    set(0o700);
    if !root {
        let denied = io::ErrorKind::PermissionDenied;
        refused(begun, Fault::Unreadable(denied), None);
        refused(removed, Fault::Unwritable(denied), None);
    }
}

#[test]
fn a_folder_goes_from_one_session_to_another() {
    let place = place();
    let work = tempfile::tempdir().unwrap();
    fs::create_dir(work.path().join("b")).unwrap();
    fs::write(work.path().join("a"), "one").unwrap();
    fs::write(work.path().join("b/c"), "two").unwrap();
    let folder = Folder::open(work.path(), Rules::default()).unwrap();
    let seen = folder.walk(&["."]).unwrap().files;
    let files = folder.list(&["."]).unwrap().files;
    let mut taking = place.begin(files).unwrap();
    let mut from = |at: usize| taking.put(&seen[at].name, folder.read(&seen[at]).unwrap());
    from(0).unwrap();
    // It changed after it was sent, and is as long as before.
    fs::write(work.path().join("b/c"), "TWO").unwrap();
    refused(from(1), Fault::Different, Some("b/c"));
    fs::write(work.path().join("b/c"), "two").unwrap();
    from(1).unwrap();
    let whole = taking.finish().unwrap();
    assert_eq!(tree(&whole), tree(work.path()));
}

const KILLED: &str = "BARK_FILES_KILLED";

fn large() -> Vec<(Found, Vec<u8>)> {
    let files = (0..8_u8).map(|n| {
        let text = vec![n; 1_500_000];
        (found(&format!("{n}/file"), &text), text)
    });
    files.collect()
}

fn take_large(received: &Received, id: &MessageId) -> PathBuf {
    let files = large();
    let offer = files.iter().map(|(file, _)| file.clone()).collect();
    let mut taking = received.begin(id, offer, &LIMITS, 0).unwrap();
    for (file, text) in &files {
        if taking.missing().any(|it| it == file) {
            taking.put(&file.name, &text[..]).unwrap();
        }
    }
    taking.finish().unwrap()
}

/// Not a test by itself: the program that the next one kills.
#[test]
fn takes_until_it_is_killed() {
    let Ok(place) = std::env::var(KILLED) else {
        return;
    };
    let mut parts = place.split('|');
    let mut part = || parts.next().unwrap();
    let (root, halves, id) = (part(), part(), part());
    take_large(
        &Received::open(Path::new(root), Path::new(halves)).unwrap(),
        &id.parse().unwrap(),
    );
    println!("whole");
}

/// The home folder is for those who send.
#[test]
fn files_arrive_also_when_the_home_folder_cannot_be_looked_at() {
    let place = place();
    take_large(&place.received, &place.id);
    let closed = tempfile::tempdir().unwrap();
    let set = |mode| fs::set_permissions(closed.path(), fs::Permissions::from_mode(mode)).unwrap();
    set(0o000);
    let child = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "takes_until_it_is_killed"])
        .env(
            KILLED,
            format!(
                "{}|{}|{}",
                place.root.display(),
                place.halves.display(),
                place.id
            ),
        )
        .env("HOME", closed.path().join("home"))
        .output();
    set(0o700);
    let child = child.unwrap();
    assert!(
        child.status.success(),
        "{}",
        String::from_utf8_lossy(&child.stdout)
    );
}

#[test]
fn a_kill_at_any_moment_leaves_all_or_nothing() {
    let place = place();
    let (mut before, mut middle, mut after) = (0, 0, 0);
    for delay in 0..40 {
        let id = MessageId::random();
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "takes_until_it_is_killed"])
            .env(
                KILLED,
                format!("{}|{}|{id}", place.root.display(), place.halves.display()),
            )
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        std::thread::sleep(Duration::from_millis(delay));
        child.kill().unwrap();
        child.wait().unwrap();
        let whole = place.root.join(id.to_string());
        let half = place.received.halves().unwrap().contains(&id);
        match (whole.exists(), half) {
            (true, false) => {
                after += 1;
                let files = large()
                    .into_iter()
                    .map(|(file, text)| (file.name.as_str().to_owned(), text));
                assert!(tree(&whole) == files.collect());
            }
            (false, true) => middle += 1,
            (false, false) => before += 1,
            (true, true) => panic!("both"),
        }
        take_large(&place.received, &id);
        let files = large()
            .into_iter()
            .map(|(file, text)| (file.name.as_str().to_owned(), text));
        assert!(tree(&whole) == files.collect());
        place.received.remove(&id).unwrap();
    }
    // Otherwise the kills came at the wrong time.
    assert!(
        middle > 0,
        "{before} before, {middle} in the middle, {after} after"
    );
}
