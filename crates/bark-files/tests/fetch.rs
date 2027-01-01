//! Files that arrive in pieces from another machine.

use std::collections::BTreeMap;
use std::fs;
use std::io::{self, BufRead as _, BufReader};
use std::os::unix::fs::{FileExt as _, PermissionsExt as _, symlink};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use bark_files::{
    Fault, Fetch, Folder, Found, Given, Limits, Next, PIECE, Received, Refusal, Rules, Run, Whole,
};
use bark_proto::{MachineKey, MessageId, SigningKey};
use rustix::process::{Resource, Rlimit, getrlimit, setrlimit};
use tempfile::TempDir;

const KIB: u64 = 1024;
const MIB: u64 = 1024 * KIB;

/// Bytes that are not the same in any two places, nor in two files.
fn content(name: &str, bytes: u64) -> Vec<u8> {
    let mut content = vec![0; usize::try_from(bytes).unwrap()];
    let mut hasher = blake3::Hasher::new();
    hasher.update(name.as_bytes());
    hasher.finalize_xof().fill(&mut content);
    content
}

struct Both {
    _temporary: TempDir,
    session: PathBuf,
    root: PathBuf,
    halves: PathBuf,
    received: Received,
    id: MessageId,
    offer: Vec<Found>,
}

/// One machine with these files, and one that has nothing yet. The offer is in the order of the names.
fn both(files: &[(&str, u64)]) -> Both {
    let temporary = tempfile::tempdir().unwrap();
    let data = temporary.path().canonicalize().unwrap();
    let (session, root, halves) = (data.join("session"), data.join("files"), data.join("half"));
    fs::create_dir(&session).unwrap();
    for (name, bytes) in files {
        let path = session.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content(name, *bytes)).unwrap();
    }
    let folder = Folder::open(&session, Rules::default()).unwrap();
    Both {
        offer: folder.list(&["."]).unwrap().files,
        received: Received::open(&root, &halves).unwrap(),
        _temporary: temporary,
        session,
        root,
        halves,
        id: MessageId::random(),
    }
}

impl Both {
    fn given(&self) -> Given {
        let folder = Folder::open(&self.session, Rules::default()).unwrap();
        Given::new(folder, self.offer.clone())
    }

    fn fetch(&self) -> Fetch {
        self.try_fetch(0).unwrap()
    }

    fn try_fetch(&self, leave_free: u64) -> Result<Fetch, Refusal> {
        let limits = Limits::default();
        let offer = self.offer.clone();
        self.received
            .fetch(&from(), &self.id, offer, &limits, leave_free, until())
    }

    fn half(&self) -> PathBuf {
        let machine = self.halves.join(from().to_string());
        machine.join(self.id.to_string())
    }

    fn arrived(&self) -> BTreeMap<PathBuf, Vec<u8>> {
        tree(&self.root.join(self.id.to_string()))
    }
}

fn from() -> MachineKey {
    SigningKey::from_bytes(&[1; 32]).machine_key()
}

fn until() -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(2_000_000_000)
}

/// Each file below a folder.
fn tree(root: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut files = BTreeMap::new();
    let mut open = vec![root.to_owned()];
    while let Some(folder) = open.pop() {
        for entry in fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            match path.is_dir() {
                true => open.push(path),
                false => {
                    let name = path.strip_prefix(root).unwrap().to_owned();
                    files.insert(name, fs::read(path).unwrap());
                }
            }
        }
    }
    files
}

fn run(file: u32, first: u32, pieces: u32) -> Next {
    Next::Ask(Run {
        file,
        first,
        pieces,
    })
}

/// Asks for all that is missing, one question at a time, and stops after `most` pieces. Which ones came.
fn take(fetch: &mut Fetch, given: &mut Given, most: usize) -> Vec<(u32, u32)> {
    let mut came = Vec::new();
    loop {
        let run = match fetch.next() {
            Next::Ask(run) => run,
            Next::Done => return came,
            Next::Wait => panic!("nothing is on its way"),
        };
        for number in run.first..run.first + run.pieces {
            if came.len() == most {
                return came;
            }
            let piece = given.piece(run.file, number).unwrap();
            assert_eq!(fetch.length(run.file, number), Some(piece.len()));
            fetch.put(run.file, number, &piece).unwrap();
            came.push((run.file, number));
        }
    }
}

fn all(fetch: &mut Fetch, given: &mut Given) -> Vec<(u32, u32)> {
    take(fetch, given, usize::MAX)
}

fn finish(fetch: Fetch) -> Result<PathBuf, Refusal> {
    fetch.whole().and_then(Whole::place)
}

#[track_caller]
fn refused<T>(result: Result<T, Refusal>, fault: Fault) {
    assert_eq!(result.err().map(|it| it.fault()), Some(fault));
}

#[test]
fn files_of_each_size_arrive() {
    let both = both(&[
        ("a", 0),
        ("b/c", 1),
        ("b/d/e", 16 * KIB),
        ("f", 16 * KIB + 1),
        ("g", MIB),
        ("h", MIB + 1),
        ("i", 3 * MIB + 500),
        ("j", 4 * MIB),
    ]);
    let mut fetch = both.fetch();
    let came = all(&mut fetch, &mut both.given());
    assert_eq!(came.len(), 1 + 1 + 1 + 1 + 2 + 4 + 4);
    assert!(!both.root.join(both.id.to_string()).exists());
    assert_eq!(finish(fetch).unwrap(), both.root.join(both.id.to_string()));
    assert_eq!(both.arrived(), tree(&both.session));
    both.received.settled(&from(), &both.id).unwrap();
    assert!(!both.half().exists(), "nor the hashes");
}

#[test]
fn only_empty_files_need_no_piece() {
    let both = both(&[("a", 0), ("b/c", 0)]);
    let mut fetch = both.fetch();
    assert_eq!(fetch.next(), Next::Done);
    finish(fetch).unwrap();
    assert_eq!(both.arrived(), tree(&both.session));
}

/// Several questions may be on their way, but the size of a file is shown by its last piece only.
#[test]
fn the_last_piece_of_a_file_comes_before_the_others() {
    let both = both(&[("a", 4 * MIB), ("b", 10), ("c", MIB + 1)]);
    let (mut fetch, mut given) = (both.fetch(), both.given());
    let mut put = |fetch: &mut Fetch, file, number| {
        let piece = given.piece(file, number).unwrap();
        fetch.put(file, number, &piece).unwrap();
    };
    assert_eq!(fetch.next(), run(0, 3, 1));
    assert_eq!(fetch.next(), run(1, 0, 1));
    assert_eq!(fetch.next(), run(2, 1, 1));
    assert_eq!(fetch.next(), Next::Wait);
    put(&mut fetch, 0, 3);
    assert_eq!(fetch.next(), run(0, 0, 3));
    assert_eq!(fetch.next(), Next::Wait);
    put(&mut fetch, 1, 0);
    assert_eq!(fetch.next(), Next::Wait);
    put(&mut fetch, 2, 1);
    assert_eq!(fetch.next(), run(2, 0, 1));
    for number in 0..3 {
        put(&mut fetch, 0, number);
        assert_eq!(fetch.next(), Next::Wait);
    }
    put(&mut fetch, 2, 0);
    assert_eq!(fetch.next(), Next::Done);
    finish(fetch).unwrap();
}

#[test]
fn it_goes_on_after_a_stop_at_any_piece() {
    let files = [("a", 3 * MIB + 5), ("b/c", 2 * MIB), ("d", 7)];
    for stop in 0..=7 {
        let both = both(&files);
        let mut given = both.given();
        let mut before = take(&mut both.fetch(), &mut given, stop);
        let mut fetch = both.fetch();
        let after = all(&mut fetch, &mut given);
        before.extend(after);
        before.sort_unstable();
        let each = [(0, 0), (0, 1), (0, 2), (0, 3), (1, 0), (1, 1), (2, 0)];
        assert_eq!(before, each, "each piece once, stopped after {stop}");
        finish(fetch).unwrap();
        assert_eq!(both.arrived(), tree(&both.session));
    }
}

#[test]
fn what_was_not_put_is_asked_for_again_after_a_stop() {
    let both = both(&[("a", 4 * MIB)]);
    let mut given = both.given();
    let mut fetch = both.fetch();
    fetch.put(0, 3, &given.piece(0, 3).unwrap()).unwrap();
    fetch.put(0, 1, &given.piece(0, 1).unwrap()).unwrap();
    drop(fetch);
    let mut fetch = both.fetch();
    assert_eq!(fetch.next(), run(0, 0, 1));
    assert_eq!(fetch.next(), run(0, 2, 1));
    assert_eq!(fetch.next(), Next::Wait);
}

fn write(path: &Path, at: u64) {
    let file = fs::OpenOptions::new().write(true).open(path).unwrap();
    file.write_all_at(b"else", at).unwrap();
}

#[test]
fn a_half_file_that_was_changed_is_mended() {
    type Change = fn(&Path);
    type Again = &'static [(u32, u32)];
    const WHOLE: Again = &[(0, 0), (0, 1), (0, 2), (0, 3)];
    let changes: [(&str, Change, Again); 7] = [
        ("nothing", |_| (), &[]),
        (
            "a piece",
            |half| write(&half.join("files/a"), MIB + 70),
            &[(0, 1)],
        ),
        (
            "longer",
            |half| write(&half.join("files/a"), 4 * MIB + 70),
            &[],
        ),
        (
            "shorter",
            |half| {
                let file = fs::OpenOptions::new()
                    .write(true)
                    .open(half.join("files/a"));
                file.unwrap().set_len(2 * MIB + 9).unwrap();
            },
            &[(0, 2), (0, 3)],
        ),
        (
            "no file",
            |half| fs::remove_file(half.join("files/a")).unwrap(),
            WHOLE,
        ),
        (
            "no hashes",
            |half| fs::remove_dir_all(half.join("hashes")).unwrap(),
            WHOLE,
        ),
        (
            "the first hash",
            |half| write(&half.join("hashes/0"), 0),
            WHOLE,
        ),
    ];
    for (what, change, again) in changes {
        // The second file keeps the message from being whole.
        let both = both(&[("a", 4 * MIB), ("b", 1)]);
        let mut given = both.given();
        let mut fetch = both.fetch();
        for number in 0..4 {
            fetch
                .put(0, number, &given.piece(0, number).unwrap())
                .unwrap();
        }
        drop(fetch);
        // The hashes are only looked at when the file is not whole.
        if what.contains("hash") {
            write(&both.half().join("files/a"), 4 * MIB);
        }
        change(&both.half());
        let mut fetch = both.fetch();
        let mut came = all(&mut fetch, &mut given);
        came.sort_unstable();
        came.retain(|(file, _)| *file == 0);
        assert_eq!(came, again, "{what}");
        finish(fetch).unwrap();
        assert_eq!(both.arrived(), tree(&both.session), "{what}");
    }
}

#[test]
fn a_piece_that_does_not_fit_comes_once_more() {
    let both = both(&[("a", 3 * MIB), ("b", 3 * MIB)]);
    let mut given = both.given();
    let right = given.piece(0, 2).unwrap();
    let mut other_byte = right.clone();
    *other_byte.last_mut().unwrap() ^= 1;
    let mut longer = right.clone();
    longer.push(0);
    let wrong = [
        ("of another file", given.piece(1, 2).unwrap()),
        ("another one of the file", given.piece(0, 1).unwrap()),
        ("another byte", other_byte),
        ("shorter", right[..right.len() - 1].to_vec()),
        ("longer", longer),
        ("nothing", Vec::new()),
    ];
    for (what, wrong) in wrong {
        let mut fetch = both.fetch();
        assert_eq!(fetch.next(), run(0, 2, 1), "{what}");
        fetch.put(0, 2, &wrong).unwrap();
        assert_eq!(fetch.next(), run(0, 2, 1), "{what}");
        refused(fetch.put(0, 2, &wrong), Fault::Different);
        // Whatever fitted of it is on the disk, but it is not taken for the piece.
        drop(fetch);
        fs::remove_dir_all(both.half()).unwrap();
    }
    let mut fetch = both.fetch();
    fetch.put(0, 2, &given.piece(0, 1).unwrap()).unwrap();
    fetch.put(1, 2, &right).unwrap();
    all(&mut fetch, &mut given);
    finish(fetch).unwrap();
    assert_eq!(both.arrived(), tree(&both.session));
}

/// One in each of two places is as bad as two in one.
#[test]
fn the_second_piece_of_a_file_that_does_not_fit_is_the_end() {
    let both = both(&[("a", 3 * MIB)]);
    let (mut fetch, mut given) = (both.fetch(), both.given());
    fetch.put(0, 2, &given.piece(0, 2).unwrap()).unwrap();
    fetch.put(0, 0, b"").unwrap();
    let refusal = fetch.put(0, 1, b"").unwrap_err();
    assert_eq!(
        (refusal.fault(), refusal.at()),
        (Fault::Different, Some("a"))
    );
    drop(fetch);
    assert_eq!(both.fetch().next(), run(0, 0, 2), "what fitted stays");
}

#[test]
fn a_size_that_is_a_lie_shows_with_the_first_piece() {
    for lie in [MIB, 2 * MIB + 9, 2 * MIB + 11, 3 * MIB, 5 * MIB] {
        let mut both = both(&[("a", 2 * MIB + 10)]);
        let mut given = both.given();
        both.offer[0].bytes = lie;
        let mut fetch = both.fetch();
        let Next::Ask(Run { first, .. }) = fetch.next() else {
            panic!("it asks");
        };
        assert_eq!(first, u32::try_from(lie.div_ceil(PIECE)).unwrap() - 1);
        // The nearest that whoever lies has: the real last piece, filled up or cut.
        let mut piece = given.piece(0, 2).unwrap();
        piece.resize(fetch.length(0, first).unwrap(), 0);
        fetch.put(0, first, &piece).unwrap();
        refused(fetch.put(0, first, &piece), Fault::Different);
    }
}

#[test]
fn an_empty_file_with_another_hash_is_refused_before_anything_is_made() {
    let mut both = both(&[("a", 10), ("b", 0)]);
    both.offer[1].hash = both.offer[0].hash;
    let refusal = both.try_fetch(0).err().unwrap();
    assert_eq!(
        (refusal.fault(), refusal.at()),
        (Fault::Different, Some("b"))
    );
    assert!(!both.half().exists());
}

#[test]
fn a_file_with_more_pieces_than_can_be_counted_is_refused() {
    let mut both = both(&[("a", 10)]);
    both.offer[0].bytes = u64::from(u32::MAX) * PIECE + 1;
    let limits = Limits {
        bytes: u64::MAX,
        ..Limits::default()
    };
    let offer = both.offer.clone();
    let taking = both
        .received
        .fetch(&from(), &both.id, offer, &limits, 0, until());
    let most = u64::from(u32::MAX) * PIECE;
    refused(taking, Fault::TooLarge { most });
    assert!(!both.half().exists());
}

/// How it goes while the program can open only so many files more.
fn with_few_files<T>(spare: u64, it: impl FnOnce() -> T) -> T {
    let open = fs::read_dir("/dev/fd").unwrap().count() as u64 - 1;
    let was = getrlimit(Resource::Nofile);
    let few = Rlimit {
        current: Some(open + spare),
        ..was
    };
    setrlimit(Resource::Nofile, few).unwrap();
    let it = it();
    setrlimit(Resource::Nofile, was).unwrap();
    it
}

/// Such a fault is over soon, and then what was fetched has to be there.
#[test]
fn half_files_stay_when_no_more_files_can_be_opened_now() {
    let both = both(&[("a", 3 * MIB), ("b/c", 5 * MIB)]);
    let mut given = both.given();
    take(&mut both.fetch(), &mut given, 5);
    let before = tree(&both.half().join("files"));
    let mut faults = 0;
    for spare in 0..14 {
        let fetch = with_few_files(spare, || both.try_fetch(0).map(drop));
        faults += usize::from(fetch.is_err());
        let after = tree(&both.half().join("files"));
        assert!(after == before, "with {spare} more: {fetch:?}");
    }
    assert!((1..14).contains(&faults), "{faults} faults");
    let left = all(&mut both.fetch(), &mut given);
    assert_eq!(left.len(), 3);
}

/// Nor is that a reason to say that they are somebody else's.
#[test]
fn files_in_their_place_are_right_when_no_more_files_can_be_opened_now() {
    let both = both(&[("a", 3 * MIB)]);
    let mut fetch = both.fetch();
    all(&mut fetch, &mut both.given());
    finish(fetch).unwrap();
    let mut faults = 0;
    for spare in 0..14 {
        let fetch = with_few_files(spare, || both.try_fetch(0).map(drop));
        if let Err(refusal) = fetch {
            let fault = refusal.fault();
            assert!(
                matches!(fault, Fault::Unreadable(_)),
                "with {spare} more: {fault:?}"
            );
            faults += 1;
        }
    }
    assert!((1..14).contains(&faults), "{faults} faults");
}

#[test]
fn a_piece_that_finds_no_file_to_open_now_takes_nothing_away() {
    let both = both(&[("a", 3 * MIB)]);
    let (mut fetch, mut given) = (both.fetch(), both.given());
    take(&mut fetch, &mut given, 1);
    let piece = given.piece(0, 0).unwrap();
    let before = tree(&both.half());
    fetch.ask_again();
    let mut faults = 0;
    while with_few_files(faults, || fetch.put(0, 0, &piece)).is_err() {
        assert!(tree(&both.half()) == before, "with {faults} more");
        faults += 1;
    }
    assert!(faults > 1);
    all(&mut fetch, &mut given);
    finish(fetch).unwrap();
}

/// That does not pass, so it may not hold up the message until its time is over.
#[test]
fn a_half_file_that_nobody_may_open_comes_anew() {
    for name in ["files/a", "hashes/0"] {
        for mode in [0, 0o400] {
            let both = both(&[("a", 3 * MIB)]);
            let mut given = both.given();
            take(&mut both.fetch(), &mut given, 2);
            let path = both.half().join(name);
            fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
            let mut fetch = both.fetch();
            assert_eq!(all(&mut fetch, &mut given).len(), 3, "{name} {mode:o}");
            finish(fetch).unwrap();
            assert_eq!(both.arrived(), tree(&both.session));
        }
    }
}

/// The disk is to blame and not the other machine, so it is not `Different`, which is for good.
#[test]
fn what_changed_after_it_was_checked_comes_once_more() {
    let both = both(&[("a", 3 * MIB), ("b", 10)]);
    let (mut fetch, mut given) = (both.fetch(), both.given());
    all(&mut fetch, &mut given);
    write(&both.half().join("files/a"), MIB + 5);
    let refusal = fetch.whole().map(drop).unwrap_err();
    assert_eq!((refusal.fault(), refusal.at()), (Fault::Changed, Some("a")));
    let mut fetch = both.fetch();
    assert_eq!(all(&mut fetch, &mut given), [(0, 1)]);
    finish(fetch).unwrap();
    assert_eq!(both.arrived(), tree(&both.session));
}

/// As when a connection breaks. Whoever sends what does not fit gets no new chance by that.
#[test]
fn what_was_on_its_way_can_be_asked_for_again() {
    let both = both(&[("a", 4 * MIB), ("b", 10)]);
    let (mut fetch, mut given) = (both.fetch(), both.given());
    assert_eq!(fetch.next(), run(0, 3, 1));
    fetch.put(0, 3, &given.piece(0, 3).unwrap()).unwrap();
    assert_eq!(fetch.next(), run(0, 0, 3));
    assert_eq!(fetch.next(), run(1, 0, 1));
    fetch.put(0, 1, b"").unwrap();
    assert_eq!(fetch.next(), run(0, 1, 1));
    assert_eq!(fetch.next(), Next::Wait);
    fetch.ask_again();
    assert_eq!(fetch.next(), run(0, 0, 3));
    assert_eq!(fetch.next(), run(1, 0, 1));
    refused(fetch.put(0, 1, b""), Fault::Different);
}

const KILLED: &str = "BARK_FILES_FETCH_KILLED";

/// Not a test by itself: the program that the next one kills.
#[test]
fn fetches_until_it_is_killed() {
    let Ok(place) = std::env::var(KILLED) else {
        return;
    };
    let mut parts = place.split('|');
    let mut part = || parts.next().unwrap();
    let (session, root, halves, id) = (part(), part(), part(), part());
    let folder = Folder::open(Path::new(session), Rules::default()).unwrap();
    let offer = folder.list(&["."]).unwrap().files;
    let received = Received::open(Path::new(root), Path::new(halves)).unwrap();
    let limits = Limits::default();
    let id = id.parse().unwrap();
    let mut fetch = received
        .fetch(&from(), &id, offer.clone(), &limits, 0, until())
        .unwrap();
    let mut given = Given::new(folder, offer);
    loop {
        for (file, number) in take(&mut fetch, &mut given, 1) {
            println!("\nput {file} {number}");
        }
        fetch.ask_again();
    }
}

/// The node is gone in the middle, and the next one goes on: what it had said to be there is not fetched again.
#[test]
fn it_goes_on_after_the_program_was_killed() {
    for most in 1..=8 {
        let both = both(&[("a", 4 * MIB + 5), ("b/c", 3 * MIB)]);
        let place = [&both.session, &both.root, &both.halves].map(|it| it.to_str().unwrap());
        let place = format!("{}|{}", place.join("|"), both.id);
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "fetches_until_it_is_killed", "--nocapture"])
            .env(KILLED, place)
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let said = BufReader::new(child.stdout.take().unwrap()).lines();
        let puts = said.filter_map(|line| {
            let line = line.unwrap();
            let (file, number) = line.strip_prefix("put ")?.split_once(' ')?;
            Some((file.parse().unwrap(), number.parse().unwrap()))
        });
        let put: Vec<(u32, u32)> = puts.take(most).collect();
        child.kill().unwrap();
        child.wait().unwrap();
        assert_eq!(put.len(), most);

        let received = Received::open(&both.root, &both.halves).unwrap();
        let both = Both { received, ..both };
        let mut fetch = both.fetch();
        let came = all(&mut fetch, &mut both.given());
        assert!(
            came.iter().all(|it| !put.contains(it)),
            "{put:?}, then {came:?}"
        );
        finish(fetch).unwrap();
        assert_eq!(both.arrived(), tree(&both.session));
    }
}

/// Whatever was done to the half files, what arrives is right.
#[test]
fn any_stops_and_any_damage_end_with_the_right_files() {
    let files = [
        ("a", 3 * MIB + 7),
        ("b/c", MIB),
        ("d", 1),
        ("e", 0),
        ("f", 2 * MIB - 1),
    ];
    let mut seed = blake3::Hasher::new().finalize_xof();
    let mut roll = |below: u64| {
        let mut bytes = [0; 8];
        seed.fill(&mut bytes);
        u64::from_le_bytes(bytes) % below
    };
    for round in 0..40 {
        let both = both(&files);
        let mut given = both.given();
        for stop in 0.. {
            let mut fetch = both.fetch();
            let most = if stop > 8 { u64::MAX } else { roll(5) };
            take(&mut fetch, &mut given, usize::try_from(most).unwrap());
            if fetch.next() == Next::Done {
                finish(fetch).unwrap();
                break;
            }
            drop(fetch);
            let half: Vec<_> = tree(&both.half()).into_iter().collect();
            let half: Vec<_> = half
                .iter()
                .filter(|(name, _)| !name.starts_with("until"))
                .collect();
            if half.is_empty() {
                continue;
            }
            let (name, content) = half[usize::try_from(roll(half.len() as u64)).unwrap()];
            let (path, bytes) = (both.half().join(name), content.len() as u64);
            let file = fs::OpenOptions::new().write(true).open(&path).unwrap();
            match roll(6) {
                0 => fs::remove_file(&path).unwrap(),
                1 => file.set_len(roll(bytes + 1)).unwrap(),
                2 => file.set_len(bytes + 1 + roll(MIB)).unwrap(),
                3 if bytes > 0 => file.write_all_at(b"x", roll(bytes)).unwrap(),
                4 => fs::remove_dir_all(both.half().join("hashes")).unwrap(),
                _ => {}
            }
        }
        assert!(both.arrived() == tree(&both.session), "round {round}");
    }
}

#[test]
fn what_nobody_offered_is_not_taken() {
    let both = both(&[("a", MIB + 1), ("b", 0)]);
    let (mut fetch, mut given) = (both.fetch(), both.given());
    let piece = given.piece(0, 0).unwrap();
    for (file, number) in [(0, 2), (0, u32::MAX), (1, 0), (2, 0), (u32::MAX, 0)] {
        assert_eq!(fetch.length(file, number), None);
        refused(fetch.put(file, number, &piece), Fault::Missing);
    }
    fetch.put(0, 0, &piece).unwrap();
    refused(fetch.put(0, 0, &piece), Fault::Taken);
    assert_eq!(all(&mut fetch, &mut given), [(0, 1)]);
    refused(fetch.put(0, 0, &piece), Fault::Taken);
}

#[test]
fn it_is_not_whole_before_the_last_piece() {
    let both = both(&[("a", 2 * MIB)]);
    let mut fetch = both.fetch();
    take(&mut fetch, &mut both.given(), 1);
    refused(finish(fetch), Fault::Missing);
    assert!(both.received.arrived().unwrap().is_empty());
}

#[test]
fn without_room_the_half_files_stay() {
    let both = both(&[("a", 3 * MIB)]);
    let mut given = both.given();
    take(&mut both.fetch(), &mut given, 2);
    refused(both.try_fetch(u64::MAX), Fault::NoRoom);
    let mut fetch = both.fetch();
    assert_eq!(all(&mut fetch, &mut given), [(0, 1)]);
    drop(fetch);
    // All of it is there, so it needs none.
    assert_eq!(both.try_fetch(u64::MAX).unwrap().next(), Next::Done);
}

/// The other machine is not to blame for that, so it does not count as a piece that does not fit.
#[test]
fn a_piece_that_cannot_be_written_is_asked_for_again() {
    let both = both(&[("a", 2 * MIB)]);
    let mut given = both.given();
    let mut fetch = both.fetch();
    let may = |mode| {
        let files = both.half().join("files");
        fs::set_permissions(files, fs::Permissions::from_mode(mode)).unwrap();
    };
    let piece = given.piece(0, 1).unwrap();
    assert_eq!(fetch.next(), run(0, 1, 1));
    may(0o500);
    for _ in 0..2 {
        let fault = Fault::Unwritable(io::ErrorKind::PermissionDenied);
        refused(fetch.put(0, 1, &piece), fault);
        assert_eq!(fetch.next(), run(0, 1, 1));
    }
    may(0o700);
    fetch.put(0, 1, b"").unwrap();
    all(&mut fetch, &mut given);
    finish(fetch).unwrap();
}

#[test]
fn only_what_is_missing_needs_room() {
    let both = both(&[("a", 40 * MIB)]);
    take(&mut both.fetch(), &mut both.given(), 39);
    // Others write to this disk too, so there is much between what it needs and what it has.
    let disk = rustix::fs::statvfs(&both.root).unwrap();
    let free = disk.f_bavail * disk.f_frsize;
    assert_eq!(
        both.try_fetch(free - 20 * MIB).unwrap().next(),
        run(0, 38, 1)
    );
}

const SHORT: &str = "BARK_FILES_FETCH_SHORT";

/// Not a test by itself: it runs where a file that gets too long is an error, and no signal that ends the program.
#[test]
fn fetches_where_a_file_cannot_get_long() {
    if std::env::var(SHORT).is_err() {
        return;
    }
    let both = both(&[("a", 3 * MIB)]);
    let (mut fetch, mut given) = (both.fetch(), both.given());
    let all_of_it = getrlimit(Resource::Fsize);
    let longest = |current| {
        let limit = Rlimit {
            current,
            ..all_of_it
        };
        setrlimit(Resource::Fsize, limit).unwrap();
    };
    let piece = given.piece(0, 2).unwrap();
    assert_eq!(fetch.next(), run(0, 2, 1));
    longest(Some(2 * MIB + 100 * KIB));
    for _ in 0..3 {
        let fault = Fault::Unwritable(io::ErrorKind::FileTooLarge);
        refused(fetch.put(0, 2, &piece), fault);
        assert_eq!(fetch.next(), run(0, 2, 1));
    }
    longest(all_of_it.current);
    fetch.put(0, 2, &piece).unwrap();
    all(&mut fetch, &mut given);
    finish(fetch).unwrap();
    assert_eq!(both.arrived(), tree(&both.session));
    println!("it was so");
}

/// As when the disk is full: the system says no in the middle of a piece. The other machine is not to blame.
#[test]
fn a_piece_that_cannot_be_written_to_its_end_is_asked_for_again() {
    let child = Command::new("bash")
        .args([
            "-c",
            "trap '' XFSZ; exec \"$0\" --exact fetches_where_a_file_cannot_get_long --nocapture",
        ])
        .arg(std::env::current_exe().unwrap())
        .env(SHORT, "1")
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&child.stdout);
    let is_so = child.status.success() && said.contains("it was so");
    assert!(is_so, "{said}{}", String::from_utf8_lossy(&child.stderr));
}

#[test]
fn what_is_in_its_place_is_not_fetched_again() {
    let both = both(&[("a", 2 * MIB), ("b", 0)]);
    let mut given = both.given();
    let mut fetch = both.fetch();
    all(&mut fetch, &mut given);
    finish(fetch).unwrap();
    let mut fetch = both.fetch();
    assert_eq!(fetch.next(), Next::Done);
    refused(fetch.put(0, 0, &given.piece(0, 0).unwrap()), Fault::Taken);
    finish(fetch).unwrap();
    // Nor when the message could not be kept.
    both.received.back(&from(), &both.id).unwrap();
    assert_eq!(both.fetch().next(), Next::Done);
}

/// A half file is written to once more after a stop. It may have become another name of something else.
#[test]
fn nothing_else_is_written_to() {
    type Link = fn(&Path, &Path) -> io::Result<()>;
    let links: [Link; 2] = [
        |from, to| symlink(from, to),
        |from, to| fs::hard_link(from, to),
    ];
    for link in links {
        for name in ["files/a", "hashes/0"] {
            let both = both(&[("a", 3 * MIB), ("b", MIB)]);
            let mut given = both.given();
            take(&mut both.fetch(), &mut given, 2);
            let other = both.session.join("../other");
            fs::rename(both.half().join(name), &other).unwrap();
            link(&other, &both.half().join(name)).unwrap();
            let before = fs::read(&other).unwrap();
            let mut fetch = both.fetch();
            all(&mut fetch, &mut given);
            finish(fetch).unwrap();
            assert_eq!(both.arrived(), tree(&both.session));
            assert!(fs::read(&other).unwrap() == before, "{name} is as it was");
        }
    }
}

#[test]
fn it_can_go_on_in_another_thread() {
    let both = both(&[("a", 2 * MIB)]);
    let (mut fetch, mut given) = (both.fetch(), both.given());
    let beside = std::thread::spawn(move || {
        all(&mut fetch, &mut given);
        fetch
    });
    finish(beside.join().unwrap()).unwrap();
    assert_eq!(both.arrived(), tree(&both.session));
}
