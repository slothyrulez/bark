//! Files that arrive: whole or not at all.

use std::collections::BTreeMap;
use std::fs;
use std::io::{self, Read};
use std::os::unix::fs::{PermissionsExt as _, symlink};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use bark_files::{Fault, FileName, Folder, Found, Limits, Received, Refusal, Rules, Taking, Whole};
use bark_proto::{MachineKey, MessageId, SigningKey};
use rustix::process::{Resource, Rlimit, getrlimit, setrlimit};
use tempfile::TempDir;

const LIMITS: Limits = Limits {
    files: 100,
    bytes: 100_000_000,
    names: 10_000,
    folders: 100,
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
        self.received
            .begin(&from(), &self.id, files, &LIMITS, 0, until())
    }

    fn whole(&self) -> PathBuf {
        self.root.join(self.id.to_string())
    }

    fn half(&self) -> PathBuf {
        self.halves
            .join(from().to_string())
            .join(self.id.to_string())
            .join("files")
    }
}

/// The machine that all of this comes from, if no other is named.
fn from() -> MachineKey {
    SigningKey::from_bytes(&[1; 32]).machine_key()
}

fn until() -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(2_000_000_000)
}

/// Both steps at once.
fn finish(taking: Taking) -> Result<PathBuf, Refusal> {
    taking.whole().and_then(Whole::place)
}

fn halves(received: &Received) -> Vec<MessageId> {
    let halves = received.halves().unwrap();
    halves.into_iter().map(|half| half.id).collect()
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
    assert_eq!(finish(taking).unwrap(), place.whole());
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
    let mut taking = received
        .begin(&from(), &place.id, offer(), &LIMITS, 0, until())
        .unwrap();
    put_all(&mut taking);
    assert_eq!(finish(taking).unwrap(), place.whole());
}

#[test]
fn only_the_user_may_read_what_arrived() {
    let place = place();
    fs::set_permissions(&place.root, fs::Permissions::from_mode(0o755)).unwrap();
    let received = Received::open(&place.root, &place.halves).unwrap();
    let mut taking = received
        .begin(&from(), &place.id, offer(), &LIMITS, 0, until())
        .unwrap();
    put_all(&mut taking);
    let whole = finish(taking).unwrap();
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
    refused(finish(taking), Fault::Missing, Some("b/c"));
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
    finish(taking).unwrap();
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
        folders: 100,
    };
    let begin = |files, limits| {
        place
            .received
            .begin(&from(), &place.id, files, limits, 0, until())
    };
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
    let begin = |leave| {
        place
            .received
            .begin(&from(), &place.id, offer(), &LIMITS, leave, until())
    };
    refused(begin(u64::MAX), Fault::NoRoom, None);
    refused(begin(1 << 60), Fault::NoRoom, None);
    assert!(!place.half().exists());
    // Folders and names need some too.
    let empty = || vec![found("a/b", b"")];
    let begun = place
        .received
        .begin(&from(), &place.id, empty(), &LIMITS, u64::MAX, until());
    refused(begun, Fault::NoRoom, None);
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
    assert_eq!(halves(&place.received), [place.id]);
    // One of the same size, one that is not whole.
    fs::write(place.half().join("a"), "x").unwrap();
    fs::write(place.half().join("b/d/e"), "b/").unwrap();
    let mut taking = place.begin(offer()).unwrap();
    assert_eq!(missing(&taking), ["a", "b/d/e"]);
    put_all(&mut taking);
    finish(taking).unwrap();
    assert_eq!(tree(&place.whole()), offered());
    // For the way back.
    assert_eq!(halves(&place.received), [place.id]);
    place.received.settled(&from(), &place.id).unwrap();
    assert!(halves(&place.received).is_empty());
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
        folders: 10_000,
    };
    let begin = || {
        place
            .received
            .begin(&from(), &place.id, files.clone(), &limits, 0, until())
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
        finish(taking).unwrap();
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
    finish(taking).unwrap();
    let again = place.begin(offer()).unwrap();
    assert!(again.missing().next().is_none());
    assert_eq!(finish(again).unwrap(), place.whole());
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
    finish(taking).unwrap();
    place.received.settled(&from(), &place.id).unwrap();
    let other = MessageId::random();
    drop(
        place
            .received
            .begin(&from(), &other, offer(), &LIMITS, 0, until())
            .unwrap(),
    );
    let third = MessageId::random();
    place.received.remove(&third).unwrap();
    assert_eq!(halves(&place.received), [other]);
    assert!(place.whole().exists());
    place.received.forget(&from(), &other).unwrap();
    assert!(halves(&place.received).is_empty());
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
    assert_eq!(finish(there.join().unwrap()).unwrap(), place.whole());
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
    finish(taking).unwrap();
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
    let whole = finish(taking).unwrap();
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
    let mut taking = received
        .begin(&from(), id, offer, &LIMITS, 0, until())
        .unwrap();
    for (file, text) in &files {
        if taking.missing().any(|it| it == file) {
            taking.put(&file.name, &text[..]).unwrap();
        }
    }
    finish(taking).unwrap()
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
        let half = place
            .halves
            .join(from().to_string())
            .join(id.to_string())
            .join("files")
            .exists();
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

#[test]
fn a_message_that_is_whole_waits_until_it_is_put_in_its_place() {
    let place = place();
    let mut taking = place.begin(offer()).unwrap();
    put_all(&mut taking);
    let whole = taking.whole().unwrap();
    assert_eq!(fs::read_dir(&place.root).unwrap().count(), 0);
    assert_eq!(tree(&place.half()), offered());
    assert_eq!(whole.place().unwrap(), place.whole());
    assert_eq!(tree(&place.whole()), offered());
    assert_eq!(place.received.arrived().unwrap(), [place.id]);
    // It may also be known only after a stop.
    place.received.back(&from(), &place.id).unwrap();
    finish(place.begin(offer()).unwrap()).unwrap();
    assert_eq!(tree(&place.whole()), offered());
}

/// The message could not be written down after its files were in their place.
#[test]
fn a_message_goes_back_with_all_its_files_and_its_time() {
    let place = place();
    let mut taking = place.begin(offer()).unwrap();
    put_all(&mut taking);
    finish(taking).unwrap();
    place.received.back(&from(), &place.id).unwrap();
    assert!(!place.whole().exists());
    assert_eq!(tree(&place.half()), offered());
    assert_eq!(place.received.halves().unwrap()[0].until, Some(until()));
    assert!(place.received.arrived().unwrap().is_empty());
    // Again, or for one that never was there.
    place.received.back(&from(), &place.id).unwrap();
    place.received.back(&from(), &MessageId::random()).unwrap();
    assert_eq!(halves(&place.received), [place.id]);
    assert!(place.begin(offer()).unwrap().missing().next().is_none());
}

/// It was where sessions may write. So it is not believed.
#[test]
fn what_was_changed_before_it_went_back_is_taken_anew() {
    let place = place();
    let mut taking = place.begin(offer()).unwrap();
    put_all(&mut taking);
    finish(taking).unwrap();
    fs::write(place.whole().join("a"), "x").unwrap();
    place.received.back(&from(), &place.id).unwrap();
    let mut taking = place.begin(offer()).unwrap();
    assert_eq!(missing(&taking), ["a"]);
    put_all(&mut taking);
    finish(taking).unwrap();
    assert_eq!(tree(&place.whole()), offered());
}

#[test]
fn a_message_takes_no_place_where_something_is() {
    for full in [true, false] {
        let place = place();
        let mut taking = place.begin(offer()).unwrap();
        put_all(&mut taking);
        let whole = taking.whole().unwrap();
        fs::create_dir(place.whole()).unwrap();
        if full {
            fs::write(place.whole().join("a"), "mine").unwrap();
        }
        refused(whole.place(), Fault::Taken, None);
        assert_eq!(tree(&place.whole()).len(), usize::from(full));
        assert_eq!(tree(&place.half()), offered());
    }
}

#[test]
fn half_a_message_keeps_the_time_when_it_is_over() {
    let place = place();
    let before = SystemTime::now() - Duration::from_secs(2);
    let mut taking = place.begin(offer()).unwrap();
    taking.put(&name("b/c"), &b"b/c"[..]).unwrap();
    drop(taking);
    let half = || place.received.halves().unwrap().pop().unwrap();
    assert_eq!((half().id, half().until), (place.id, Some(until())));
    assert!(half().begun > before && half().begun < before + Duration::from_secs(60));
    // The last word counts, and what is there stays.
    let later = until() + Duration::from_secs(5);
    let begin = |until| {
        place
            .received
            .begin(&from(), &place.id, offer(), &LIMITS, 0, until)
    };
    assert_eq!(missing(&begin(later).unwrap()), ["a", "b/d/e"]);
    assert_eq!(half().until, Some(later));
    drop(begin(UNIX_EPOCH - Duration::from_secs(5)).unwrap());
    assert_eq!(half().until, Some(UNIX_EPOCH));
}

/// Then it goes by when it was begun.
#[test]
fn a_time_that_cannot_be_read_is_none() {
    let place = place();
    drop(place.begin(offer()).unwrap());
    let file = place.half().with_file_name("until");
    let until = || place.received.halves().unwrap().pop().unwrap().until;
    for text in [
        "",
        "soon",
        "-5",
        "99999999999999999999",
        "18446744073709551615",
    ] {
        fs::write(&file, text).unwrap();
        assert_eq!(until(), None, "{text}");
    }
    // Nobody waits at a pipe.
    fs::remove_file(&file).unwrap();
    assert_eq!(until(), None);
    assert!(
        Command::new("mkfifo")
            .arg(&file)
            .status()
            .unwrap()
            .success()
    );
    assert_eq!(until(), None);
    // And it is mended by the next one who begins.
    drop(place.begin(offer()).unwrap());
    assert!(until().is_some());
}

/// Else it would show only when a whole message cannot be put in its place.
#[test]
fn both_folders_have_to_be_on_one_disk() {
    use std::os::unix::fs::MetadataExt as _;
    let one = tempfile::tempdir().unwrap();
    let other = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let disk = |place: &TempDir| fs::metadata(place.path()).unwrap().dev();
    let opened = Received::open(&one.path().join("files"), &other.path().join("half"));
    match disk(&one) == disk(&other) {
        true => assert!(opened.is_ok()),
        false => refused(opened, Fault::TwoDisks, None),
    }
}

/// The second one would write into the folder that the first one has put in its place.
#[test]
fn only_one_takes_the_files_of_a_message_at_a_time() {
    let place = place();
    let busy = || {
        refused(place.begin(offer()), Fault::Busy, None);
        refused(place.received.back(&from(), &place.id), Fault::Busy, None);
        refused(
            place.received.settled(&from(), &place.id),
            Fault::Busy,
            None,
        );
        refused(place.received.forget(&from(), &place.id), Fault::Busy, None);
        refused(place.received.remove(&place.id), Fault::Busy, None);
    };
    let mut taking = place.begin(offer()).unwrap();
    busy();
    let other = MessageId::random();
    drop(
        place
            .received
            .begin(&from(), &other, offer(), &LIMITS, 0, until())
            .unwrap(),
    );
    place.received.forget(&from(), &other).unwrap();
    put_all(&mut taking);
    let whole = taking.whole().unwrap();
    busy();
    whole.place().unwrap();
    place.received.back(&from(), &place.id).unwrap();
    // Also when it ends without a result.
    drop(place.begin(offer()).unwrap());
    refused(place.begin(Vec::new()), Fault::Nothing, None);
    drop(place.begin(offer()).unwrap());
    place.received.forget(&from(), &place.id).unwrap();
    assert!(halves(&place.received).is_empty());
}

type Change<'a> = &'a dyn Fn(&Path);

/// Hours may be between the check of the first file and the end of the last one.
#[test]
fn what_changed_before_the_end_does_not_arrive() {
    let changes: [(Change, Fault, Option<&str>); 5] = [
        (
            &|half| fs::write(half.join("a"), "x").unwrap(),
            Fault::Different,
            Some("a"),
        ),
        (
            &|half| fs::write(half.join("b/c"), "longer").unwrap(),
            Fault::Different,
            Some("b/c"),
        ),
        (
            &|half| fs::remove_file(half.join("a")).unwrap(),
            Fault::Different,
            Some("a"),
        ),
        (
            &|half| fs::write(half.join("new"), "").unwrap(),
            Fault::Changed,
            None,
        ),
        // It would hold up whoever opens it.
        (
            &|half| {
                fs::remove_file(half.join("a")).unwrap();
                let made = Command::new("mkfifo").arg(half.join("a")).status();
                assert!(made.unwrap().success());
            },
            Fault::Changed,
            None,
        ),
    ];
    for (change, fault, at) in changes {
        let place = place();
        let mut taking = place.begin(offer()).unwrap();
        put_all(&mut taking);
        change(&place.half());
        refused(taking.whole().map(drop), fault, at);
        assert!(!place.whole().exists());
        let mut taking = place.begin(offer()).unwrap();
        put_all(&mut taking);
        finish(taking).unwrap();
        assert_eq!(tree(&place.whole()), offered());
    }
}

/// Not a test by itself: it runs where no file may get longer than 512,000 bytes.
#[test]
fn takes_where_a_file_cannot_get_long() {
    if std::env::var(SHORT).is_err() {
        return;
    }
    let place = place();
    let text = vec![7; 1_500_000];
    let mut taking = place
        .begin(vec![found("a", b"a"), found("long", &text)])
        .unwrap();
    taking.put(&name("a"), &b"a"[..]).unwrap();
    let fault = Fault::Unwritable(io::ErrorKind::FileTooLarge);
    refused(taking.put(&name("long"), &text[..]), fault, Some("long"));
    assert_eq!(
        tree(&place.half()),
        BTreeMap::from([("a".to_owned(), b"a".to_vec())])
    );
    assert_eq!(missing(&taking), ["long"]);
    println!("it was so");
}

/// A Mac gives a program 256 open files.
#[test]
fn the_deepest_offer_can_be_deleted_with_few_open_files() {
    let place = place();
    let deep = |last: &str| "d/".repeat(63) + last;
    let mut taking = place.begin(vec![found(&deep("a"), b"a")]).unwrap();
    taking.put(&name(&deep("a")), &b"a"[..]).unwrap();
    drop(taking);
    // Each test has a process of its own.
    let few = Rlimit {
        current: Some(100),
        ..getrlimit(Resource::Nofile)
    };
    setrlimit(Resource::Nofile, few).unwrap();
    // Another offer deletes what is there, and so does the end.
    drop(place.begin(offer()).unwrap());
    assert!(tree(&place.half()).is_empty());
    place.received.forget(&from(), &place.id).unwrap();
    assert!(halves(&place.received).is_empty());
}

const SHORT: &str = "BARK_FILES_SHORT";

/// As when the disk is full: the system says no in the middle of a file.
#[test]
fn a_file_that_cannot_be_written_to_its_end_leaves_nothing() {
    let child = Command::new("bash")
        .args(["-c", "trap '' XFSZ; ulimit -f 500; exec \"$0\" --exact takes_where_a_file_cannot_get_long --nocapture"])
        .arg(std::env::current_exe().unwrap())
        .env(SHORT, "1")
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&child.stdout);
    assert!(
        child.status.success() && said.contains("it was so"),
        "{said}"
    );
}

/// One of them may be settled while somebody asks for all.
#[test]
fn halves_can_be_asked_for_while_some_go() {
    let place = place();
    let done = std::sync::atomic::AtomicBool::new(false);
    std::thread::scope(|scope| {
        scope.spawn(|| {
            while !done.load(std::sync::atomic::Ordering::Relaxed) {
                let id = MessageId::random();
                drop(
                    place
                        .received
                        .begin(&from(), &id, offer(), &LIMITS, 0, until())
                        .unwrap(),
                );
                place.received.settled(&from(), &id).unwrap();
                // Without this they would pile up until the disk is full, if they were not deleted.
                let half = place.halves.join(from().to_string()).join(id.to_string());
                assert!(!half.exists());
            }
        });
        let all: Vec<_> = (0..20_000).map(|_| place.received.halves()).collect();
        done.store(true, std::sync::atomic::Ordering::Relaxed);
        assert!(
            all.iter()
                .any(|halves| halves.as_ref().is_ok_and(|it| !it.is_empty()))
        );
        assert_eq!(all.into_iter().find_map(Result::err), None);
    });
}

/// Whatever lies in `half` where a message or its time should be, it is not followed, not waited for, and it goes.
#[test]
fn what_is_in_the_way_is_no_hindrance() {
    let place = place();
    let outside = place.halves.with_file_name("outside");
    let made = place.half().parent().unwrap().to_owned();
    let link = |at: &Path| symlink(&outside, at).unwrap();
    let pipe = |at: &Path| assert!(Command::new("mkfifo").arg(at).status().unwrap().success());
    let ways: [Change; 6] = [
        &|half| fs::write(half, "").unwrap(),
        &link,
        &pipe,
        &|half| {
            fs::create_dir(half).unwrap();
            link(&half.join("until.new"));
        },
        &|half| {
            fs::create_dir(half).unwrap();
            pipe(&half.join("until.new"));
        },
        &|half| {
            fs::create_dir(half).unwrap();
            fs::create_dir(half.join("until.new")).unwrap();
        },
    ];
    for (count, way) in ways.iter().enumerate() {
        for remove in [false, true] {
            fs::write(&outside, "mine").unwrap();
            fs::create_dir_all(made.parent().unwrap()).unwrap();
            way(&made);
            if remove {
                place.received.forget(&from(), &place.id).unwrap();
                assert!(made.symlink_metadata().is_err(), "{count}");
            }
            let mut taking = place.begin(offer()).unwrap();
            put_all(&mut taking);
            finish(taking).unwrap();
            assert_eq!(fs::read(&outside).unwrap(), b"mine", "{count}");
            place.received.forget(&from(), &place.id).unwrap();
            place.received.remove(&place.id).unwrap();
            fs::remove_dir(made.parent().unwrap()).unwrap();
        }
    }
}

/// What it leads to could change after it was checked, and is not bark's to give away.
#[test]
fn a_link_to_the_same_files_does_not_count_as_them() {
    let place = place();
    let mut taking = place.begin(offer()).unwrap();
    put_all(&mut taking);
    drop(taking);
    let files = place.half();
    let outside = place.halves.with_file_name("outside");
    fs::rename(&files, &outside).unwrap();
    symlink(&outside, &files).unwrap();
    let taking = place.begin(offer()).unwrap();
    assert_eq!(taking.missing().count(), offer().len());
    assert_eq!(fs::read_dir(&outside).unwrap().count(), 2);
}

/// Its author chooses the id, so two machines can choose the same.
#[test]
fn two_machines_with_the_same_id_do_not_meet() {
    let place = place();
    let other = SigningKey::from_bytes(&[2; 32]).machine_key();
    let theirs = || vec![found("a", b"theirs")];
    let begin = || {
        place
            .received
            .begin(&other, &place.id, theirs(), &LIMITS, 0, until())
    };
    let mut taking = place.begin(offer()).unwrap();
    let mut second = begin().unwrap();
    second.put(&name("a"), &b"theirs"[..]).unwrap();
    assert_eq!(missing(&taking), ["a", "b/c", "b/d/e"]);
    put_all(&mut taking);
    finish(taking).unwrap();
    // The first one is there, and nothing that is done with the second one touches it.
    refused(second.whole().unwrap().place(), Fault::Taken, None);
    refused(begin(), Fault::Taken, None);
    let mut machines: Vec<_> = place
        .received
        .halves()
        .unwrap()
        .into_iter()
        .map(|half| half.from)
        .collect();
    machines.sort_by_key(ToString::to_string);
    let mut both = [from(), other];
    both.sort_by_key(ToString::to_string);
    assert_eq!(machines, both);
    place.received.forget(&other, &place.id).unwrap();
    assert_eq!(tree(&place.whole()), offered());
    assert_eq!(place.received.halves().unwrap()[0].from, from());
    place.received.settled(&from(), &place.id).unwrap();
    assert_eq!(tree(&place.whole()), offered());
}

const SYNCED: &str = "BARK_FILES_SYNCED";

/// Not a test by itself: the next one watches what it asks of the system.
#[test]
fn asks_the_disk_to_keep_it() {
    if std::env::var(SYNCED).is_err() {
        return;
    }
    let place = place();
    let step = |name: &str| fs::write(place.halves.with_file_name(name), "").unwrap();
    step("STEP-begin");
    let mut taking = place.begin(offer()).unwrap();
    step("STEP-put");
    put_all(&mut taking);
    step("STEP-whole");
    let whole = taking.whole().unwrap();
    step("STEP-place");
    whole.place().unwrap();
    step("STEP-again");
    drop(place.begin(offer()).unwrap().whole().unwrap());
    step("STEP-settled");
    place.received.settled(&from(), &place.id).unwrap();
    step("STEP-end");
}

/// A loss of power cannot be tried here. What was asked of the disk can be seen.
#[test]
#[cfg_attr(not(target_os = "linux"), ignore = "it needs strace")]
fn all_is_safe_on_the_disk_before_it_is_in_its_place() {
    let ran = Command::new("strace")
        .args(["-f", "-qq", "-y", "-e", "trace=fsync,openat"])
        .arg(std::env::current_exe().unwrap())
        .args(["--exact", "asks_the_disk_to_keep_it"])
        .env(SYNCED, "1")
        .output()
        .expect("strace is installed");
    let said = String::from_utf8_lossy(&ran.stderr);
    // What was synced in each step, from the folder of all data on.
    let synced = |from: &str, to: &str| {
        let (_, rest) = said.split_once(from).expect(from);
        let (step, _) = rest.split_once(to).expect(to);
        let paths = step
            .lines()
            .filter_map(|line| line.split_once("fsync(")?.1.split_once('<'));
        let paths = paths.filter_map(|(_, path)| Some(path.split_once('>')?.0.to_owned()));
        paths.collect::<Vec<_>>()
    };
    let ends = |paths: &[String], ends: &[&str]| {
        for end in ends {
            assert!(
                paths.iter().any(|path| path.ends_with(end)),
                "{end} in {paths:?}"
            );
        }
    };
    // It says whose the files are. An empty one would keep them for nobody.
    ends(&synced("STEP-begin", "STEP-put"), &["/until.new"]);
    let files = ["/a", "/b/c", "/b/d/e", "/b", "/b/d"];
    let whole = synced("STEP-whole", "STEP-place");
    ends(&whole, &files);
    ends(&whole, &["/files", "/half"]);
    assert_eq!(whole.len(), 9, "{whole:?}");
    // It is done while nobody else gets an answer.
    assert_eq!(synced("STEP-place", "STEP-again"), [""; 0]);
    // As after a kill: nobody knows whether it was kept.
    let again = synced("STEP-again", "STEP-settled");
    ends(&again, &files);
    ends(&again, &["/files"]);
    ends(&synced("STEP-settled", "STEP-end"), &["/files"]);
}

/// Whose files are in their place can be seen, so nobody gives back or shares what came from another machine.
#[test]
fn the_files_of_another_machine_stay_in_their_place() {
    let place = place();
    let other = SigningKey::from_bytes(&[2; 32]).machine_key();
    let begin = |files| {
        place
            .received
            .begin(&other, &place.id, files, &LIMITS, 0, until())
    };
    let theirs = || vec![found("a", b"theirs")];
    let mut second = begin(theirs()).unwrap();
    second.put(&name("a"), &b"theirs"[..]).unwrap();
    drop(second);
    place.received.back(&other, &place.id).unwrap();
    let mut taking = place.begin(offer()).unwrap();
    put_all(&mut taking);
    finish(taking).unwrap();

    place.received.back(&other, &place.id).unwrap();
    assert_eq!(tree(&place.whole()), offered());
    refused(begin(offer()), Fault::Taken, None);
    // What the second one had is still there.
    place.received.back(&from(), &place.id).unwrap();
    assert!(place.whole().symlink_metadata().is_err());
    assert_eq!(missing(&begin(theirs()).unwrap()), [""; 0]);
    assert_eq!(missing(&place.begin(offer()).unwrap()), [""; 0]);

    // Once it is settled, nothing goes back any more, and it is only the store that knows whose it is.
    finish(place.begin(offer()).unwrap()).unwrap();
    place.received.settled(&from(), &place.id).unwrap();
    for machine in [from(), other] {
        place.received.back(&machine, &place.id).unwrap();
        assert_eq!(tree(&place.whole()), offered());
    }
}

/// Else who begins with it meanwhile finds a part of the files, and that is a refusal for good.
#[test]
fn nobody_begins_while_the_files_are_deleted() {
    let place = place();
    let begins = || match place.begin(offer()) {
        Ok(mut taking) => {
            put_all(&mut taking);
            taking.whole().and_then(|whole| whole.place()).map(drop)
        }
        Err(error) => Err(error),
    };
    let done = std::sync::atomic::AtomicBool::new(false);
    std::thread::scope(|scope| {
        scope.spawn(|| {
            while !done.load(std::sync::atomic::Ordering::Relaxed) {
                let _ = place.received.remove(&place.id);
            }
        });
        let all: Vec<_> = (0..3_000).map(|_| begins()).collect();
        done.store(true, std::sync::atomic::Ordering::Relaxed);
        let faults = all.iter().filter_map(|it| it.as_ref().err());
        let other: Vec<_> = faults
            .map(Refusal::fault)
            .filter(|it| *it != Fault::Busy)
            .collect();
        assert_eq!(other, []);
        assert!(all.iter().any(Result::is_ok));
    });
}

/// Whoever deletes old files leaves those of a half message, so it must not hear that there is none.
#[test]
fn half_messages_that_cannot_be_looked_at_are_an_error() {
    let place = place();
    drop(place.begin(offer()).unwrap());
    let theirs = place.halves.join(from().to_string());
    let set = |mode| fs::set_permissions(&theirs, fs::Permissions::from_mode(mode)).unwrap();
    // Their names can be read, and nothing else.
    set(0o400);
    let halves = place.received.halves();
    set(0o700);
    let denied = Fault::Unreadable(io::ErrorKind::PermissionDenied);
    assert_eq!(halves.unwrap_err().fault(), denied);
    assert_eq!(place.received.halves().unwrap().len(), 1);
}

#[test]
fn it_has_the_files_of_a_message_while_they_are_in_their_place() {
    let place = place();
    let has = || place.received.has(&place.id).unwrap();
    let mut taking = place.begin(offer()).unwrap();
    put_all(&mut taking);
    assert!(!has());
    finish(taking).unwrap();
    assert!(has());
    place.received.back(&from(), &place.id).unwrap();
    assert!(!has());
}

/// The same one level higher: it stops neither this machine nor the others.
#[test]
fn what_lies_where_a_machine_should_be_is_no_hindrance() {
    let place = place();
    let outside = place.halves.with_file_name("outside");
    let theirs = outside.join(place.id.to_string());
    let at = place.halves.join(from().to_string());
    let other = SigningKey::from_bytes(&[2; 32]).machine_key();
    drop(
        place
            .received
            .begin(&other, &place.id, offer(), &LIMITS, 0, until())
            .unwrap(),
    );
    let ways: [Change; 2] = [&|at| fs::write(at, "").unwrap(), &|at| {
        symlink(&outside, at).unwrap()
    }];
    for (count, way) in ways.iter().enumerate() {
        for forget in [false, true] {
            fs::create_dir_all(&theirs).unwrap();
            way(&at);
            let halves = place.received.halves().unwrap();
            assert_eq!(
                halves.iter().map(|half| half.from).collect::<Vec<_>>(),
                [other],
                "{count}"
            );
            if forget {
                place.received.back(&from(), &place.id).unwrap();
                place.received.settled(&from(), &place.id).unwrap();
                place.received.forget(&from(), &place.id).unwrap();
            }
            let mut taking = place.begin(offer()).unwrap();
            put_all(&mut taking);
            finish(taking).unwrap();
            assert!(theirs.is_dir() && tree(&theirs).is_empty(), "{count}");
            place.received.settled(&from(), &place.id).unwrap();
            place.received.remove(&place.id).unwrap();
            fs::remove_dir(&at).unwrap();
        }
    }
}

/// The first message of a machine makes its folder, and another one may be about to look at it.
#[test]
fn many_first_messages_of_a_machine_can_come_at_once() {
    for _ in 0..300 {
        let place = place();
        std::thread::scope(|scope| {
            let begins = || {
                let id = MessageId::random();
                let begun = place
                    .received
                    .begin(&from(), &id, offer(), &LIMITS, 0, until());
                begun.map(drop)
            };
            let all = [0; 4].map(|_| scope.spawn(begins));
            for one in all {
                one.join().unwrap().unwrap();
            }
        });
    }
}

/// A session cannot write there, but another program of the user can.
#[test]
fn nothing_is_written_through_a_folder_that_became_a_link() {
    let place = place();
    let outside = place.halves.with_file_name("outside");
    fs::create_dir(&outside).unwrap();
    let mut taking = place
        .begin(vec![found("a", b"one"), found("b/c", b"two")])
        .unwrap();
    symlink(&outside, place.half().join("b")).unwrap();
    assert!(taking.put(&name("b/c"), &b"two"[..]).is_err());
    assert!(tree(&outside).is_empty());
}

/// A half folder may have lost its files before that: for want of room, or by a kill. That says nothing of whose files
/// are in their place, also if their folder has the number of the one that was deleted.
#[test]
fn a_half_message_that_lost_its_files_takes_no_others() {
    let other = SigningKey::from_bytes(&[2; 32]).machine_key();
    for way in [
        "no room",
        "a kill in the middle",
        "never noted",
        "deleted from its place",
    ] {
        let place = place();
        let begin = |files, leave_free| {
            place
                .received
                .begin(&other, &place.id, files, &LIMITS, leave_free, until())
        };
        let half = place
            .halves
            .join(other.to_string())
            .join(place.id.to_string());
        let mut taking = begin(offer(), 0).unwrap();
        put_all(&mut taking);
        match way {
            "no room" => {
                drop(taking);
                refused(begin(vec![found("x", b"x")], u64::MAX), Fault::NoRoom, None);
            }
            "a kill in the middle" => {
                drop(taking);
                fs::remove_dir_all(half.join("files")).unwrap();
            }
            "never noted" => {
                drop(taking);
                fs::remove_dir_all(half.join("files")).unwrap();
                fs::remove_file(half.join("until")).unwrap();
            }
            _ => {
                finish(taking).unwrap();
                place.received.remove(&place.id).unwrap();
            }
        }
        assert!(half.is_dir() && !half.join("files").exists(), "{way}");

        let mut taking = place.begin(offer()).unwrap();
        put_all(&mut taking);
        finish(taking).unwrap();
        refused(begin(offer(), 0), Fault::Taken, None);
        place.received.back(&other, &place.id).unwrap();
        assert_eq!(tree(&place.whole()), offered(), "{way}");
        assert_eq!(missing(&place.begin(offer()).unwrap()), [""; 0], "{way}");
        place.received.back(&from(), &place.id).unwrap();
        assert!(!place.whole().exists(), "{way}");
    }
}

/// Who can write to the folder of a half message could else lead bark to a file of somebody else.
#[test]
fn a_note_that_is_a_link_is_not_read() {
    let place = place();
    let mut taking = place.begin(offer()).unwrap();
    put_all(&mut taking);
    finish(taking).unwrap();
    let note = place.half().with_file_name("until");
    let outside = place.halves.with_file_name("outside");
    fs::rename(&note, &outside).unwrap();
    symlink(&outside, &note).unwrap();
    assert_eq!(place.received.halves().unwrap()[0].until, None);
    // Then nobody can say whose files these are.
    place.received.back(&from(), &place.id).unwrap();
    assert_eq!(tree(&place.whole()), offered());
}
