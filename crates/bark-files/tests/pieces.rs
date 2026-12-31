//! Files in pieces, as one machine gives them to another.

use std::fs;
use std::os::unix::fs::symlink;
use std::path::Path;

use bark_files::{Fault, Folder, Given, PIECE, PIECE_MAX, Refusal, Rules, length};
use proptest::prelude::*;
use rustix::process::{Resource, Rlimit, getrlimit, setrlimit};
use tempfile::TempDir;

const KIB: u64 = 1024;
const MIB: u64 = 1024 * KIB;

/// Bytes that are not the same in any two places.
fn content(bytes: u64) -> Vec<u8> {
    let mut content = vec![0; usize::try_from(bytes).unwrap()];
    blake3::Hasher::new().finalize_xof().fill(&mut content);
    content
}

/// Files with these contents, called `0`, `1` and so on.
fn given(contents: &[Vec<u8>]) -> (TempDir, Given) {
    let temporary = tempfile::tempdir().unwrap();
    for (number, content) in contents.iter().enumerate() {
        fs::write(temporary.path().join(number.to_string()), content).unwrap();
    }
    let folder = Folder::open(temporary.path(), Rules::default()).unwrap();
    let files = folder.list(&["."]).unwrap().files;
    (temporary, Given::new(folder, files))
}

fn refused<T>(result: Result<T, Refusal>, fault: Fault) {
    assert_eq!(result.err().map(|it| it.fault()), Some(fault));
}

/// No length is sent with a piece: both sides have to come to the same one.
fn each_length_is_right(bytes: u64) {
    let (_folder, mut given) = given(&[content(bytes)]);
    let pieces = u32::try_from(bytes.div_ceil(PIECE)).unwrap();
    for number in 0..pieces {
        let piece = given.piece(0, number).unwrap();
        assert_eq!(
            length(bytes, number),
            Some(piece.len()),
            "piece {number} of {bytes}"
        );
        assert!(piece.len() <= PIECE_MAX);
    }
    assert_eq!(length(bytes, pieces), None, "{bytes}");
    refused(given.piece(0, pieces), Fault::Missing);
}

#[test]
fn the_length_of_a_piece_follows_from_the_size_of_its_file() {
    let whole = [0, KIB, 16 * KIB, 32 * KIB, 48 * KIB, 512 * KIB];
    let whole = whole.into_iter().chain((1..=9).map(|it| it * MIB));
    for bytes in whole {
        each_length_is_right(bytes);
        each_length_is_right(bytes + 1);
        each_length_is_right(bytes + 16 * KIB);
        if bytes > 0 {
            each_length_is_right(bytes - 1);
        }
    }
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 100, failure_persistence: None, ..ProptestConfig::default() })]

    #[test]
    fn the_length_of_a_piece_is_right_for_any_size(bytes in 0..6 * MIB) {
        each_length_is_right(bytes);
    }

    /// The size is only what the other machine says.
    #[test]
    fn no_size_makes_a_piece_too_long(bytes: u64, number: u32) {
        prop_assert!(length(bytes, number).is_none_or(|it| it <= PIECE_MAX));
    }
}

#[test]
fn a_size_that_is_too_large_has_no_pieces() {
    let most = u64::from(u32::MAX) * PIECE;
    assert!(length(most, u32::MAX - 1).is_some());
    for bytes in [most + 1, u64::MAX - 1, u64::MAX] {
        assert_eq!(length(bytes, 0), None, "{bytes}");
    }
}

/// Not one byte leaves that was not offered.
#[test]
fn a_file_that_changed_is_not_given() {
    type Change = fn(&Path);
    let changes: [(Change, Fault); 7] = [
        (
            |file| fs::write(file, &content(3 * MIB)[1..]).unwrap(),
            Fault::Changed,
        ),
        (
            |file| fs::write(file, vec![0; 3 << 20]).unwrap(),
            Fault::Changed,
        ),
        (
            |file| fs::write(file, content(3 * MIB + 1)).unwrap(),
            Fault::Changed,
        ),
        (|file| fs::write(file, b"").unwrap(), Fault::Changed),
        (|file| fs::remove_file(file).unwrap(), Fault::Missing),
        (
            |file| {
                fs::rename(file, file.with_file_name("other")).unwrap();
                symlink("other", file).unwrap();
            },
            Fault::Link,
        ),
        (
            |file| {
                fs::remove_file(file).unwrap();
                fs::create_dir(file).unwrap();
            },
            Fault::Changed,
        ),
    ];
    for (count, (change, fault)) in changes.into_iter().enumerate() {
        let (folder, mut given) = given(&[content(3 * MIB)]);
        change(&folder.path().join("0"));
        let refusal = given.piece(0, 1).unwrap_err();
        assert_eq!(
            (refusal.fault(), refusal.at()),
            (fault, Some("0")),
            "{count}"
        );
    }
}

#[test]
fn a_file_that_changes_between_two_pieces_is_not_given() {
    let (folder, mut given) = given(&[content(3 * MIB), content(10)]);
    let path = folder.path().join("0");
    given.piece(0, 0).unwrap();
    let mut other = content(3 * MIB);
    other[2 << 20] ^= 1;
    fs::write(&path, &other).unwrap();
    given.piece(0, 1).unwrap();
    refused(given.piece(0, 2), Fault::Changed);
    given.piece(1, 0).unwrap();
}

/// Each time all of it would be read, as often as the other machine asks.
#[test]
fn a_file_that_was_refused_is_not_read_again() {
    let (folder, mut given) = given(&[content(3 * MIB), content(10)]);
    let path = folder.path().join("0");
    fs::write(&path, b"other").unwrap();
    let refusal = given.piece(0, 0).unwrap_err();
    assert_eq!(refusal.fault(), Fault::Changed);
    // Whoever looked at it now would find it right.
    fs::write(&path, content(3 * MIB)).unwrap();
    for number in 0..3 {
        assert_eq!(given.piece(0, number).unwrap_err(), refusal);
    }
    given.piece(1, 0).unwrap();
    refused(given.piece(0, 3), Fault::Missing);
}

/// For the other machine a refusal is for good, and that would be wrong of a file that is as it was.
#[test]
fn a_file_that_cannot_be_opened_now_is_given_later() {
    let (_folder, mut given) = given(&[content(3 * MIB)]);
    let open = fs::read_dir("/dev/fd").unwrap().count() as u64 - 1;
    let was = getrlimit(Resource::Nofile);
    let none = Rlimit {
        current: Some(open),
        ..was
    };
    setrlimit(Resource::Nofile, none).unwrap();
    let refusal = given.piece(0, 0).unwrap_err();
    setrlimit(Resource::Nofile, was).unwrap();
    assert!(matches!(refusal.fault(), Fault::Unreadable(_)));
    given.piece(0, 0).unwrap();
}

/// As editors save: under another name, and then in its place.
#[test]
fn a_file_that_is_replaced_goes_on_until_another_is_asked_for() {
    let (folder, mut given) = given(&[content(2 * MIB), content(10)]);
    given.piece(0, 0).unwrap();
    fs::write(folder.path().join("new"), b"new").unwrap();
    fs::rename(folder.path().join("new"), folder.path().join("0")).unwrap();
    given.piece(0, 1).unwrap();
    given.piece(1, 0).unwrap();
    refused(given.piece(0, 1), Fault::Changed);
}

#[test]
fn a_file_that_is_not_there_is_refused() {
    let (_folder, mut given) = given(&[content(10)]);
    for (file, number) in [(0, 1), (0, u32::MAX), (1, 0), (u32::MAX, u32::MAX)] {
        refused(given.piece(file, number), Fault::Missing);
    }
}
