//! Files in pieces, as one machine gives them to another.

use std::fs;

use bark_files::{Fault, Folder, Given, PIECE, PIECE_MAX, Refusal, Rules, length};
use proptest::prelude::*;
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
