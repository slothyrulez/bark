//! What another machine says that it has. Nothing of it is believed.

use bark_files::{Fault, FileNameError, Limits, Refusal, check};

const LIMITS: Limits = Limits {
    files: 3,
    bytes: 100,
    names: 5_000,
    folders: 100,
};

fn refused(files: &[(&str, u64)]) -> Refusal {
    check(files.iter().copied(), &LIMITS).unwrap_err()
}

#[test]
fn an_honest_offer_is_taken_in_its_order() {
    let names = check([("b", 50), ("a/c", 0), ("a/b", 50)], &LIMITS).unwrap();
    let names: Vec<_> = names.iter().map(|name| name.as_str()).collect();
    assert_eq!(names, ["b", "a/c", "a/b"]);
}

#[test]
fn a_bad_name_refuses_all_of_it_and_is_told_apart() {
    let refusal = refused(&[("fine", 1), ("../out", 1)]);
    assert_eq!(refusal.fault(), Fault::Name(FileNameError::Leads));
    assert_eq!(refusal.at(), Some("../out"));
}

#[test]
fn an_offer_without_a_file_is_none() {
    assert_eq!(refused(&[]).fault(), Fault::Nothing);
}

#[test]
fn the_sizes_count_together() {
    assert!(check([("a", 99), ("b", 1)], &LIMITS).is_ok());
    let refusal = refused(&[("a", 99), ("b", 2)]);
    assert_eq!(refusal.fault(), Fault::TooLarge { most: 100 });
    assert_eq!(refusal.at(), Some("b"));
}

/// Sizes that are a lie must not come round to a small sum.
#[test]
fn huge_sizes_do_not_overflow() {
    for sizes in [
        [u64::MAX, 1],
        [1, u64::MAX],
        [1 << 63, 1 << 63],
        [1 << 60, 0],
    ] {
        let refusal = refused(&[("a", sizes[0]), ("b", sizes[1])]);
        assert_eq!(refusal.fault(), Fault::TooLarge { most: 100 });
    }
}

/// It is read only as far as it may be long.
#[test]
fn an_endless_offer_ends() {
    let names: Vec<_> = (0..10).map(|n| n.to_string()).collect();
    let mut read = 0;
    let offer = names.iter().inspect(|_| read += 1);
    let refusal = check(offer.map(|name| (name.as_str(), 0)), &LIMITS).unwrap_err();
    assert_eq!(refusal.fault(), Fault::TooMany { most: 3 });
    assert_eq!(read, 4);
}

/// On a Mac these are one file, so the second would be written over the first.
#[test]
fn two_names_that_differ_in_case_are_refused() {
    for (one, other) in [
        ("a", "a"),
        ("Read.me", "READ.ME"),
        ("src/A", "SRC/a"),
        ("É", "é"),
        ("STRASSE", "straße"),
        ("ẞ", "ß"),
        ("ẞ", "SS"),
        ("ΟΔΟΣ", "οδος"),
    ] {
        let refusal = refused(&[(one, 1), (other, 1)]);
        assert_eq!(refusal.fault(), Fault::Same, "{one} {other}");
        assert_eq!(refusal.at(), Some(other));
    }
}

/// On a Mac these are one file as well: `é` as one character, and as `e` with a mark. Whoever writes the second
/// must find the first there and stop.
#[test]
#[ignore = "only case is compared: this needs the tables of Unicode for a character that can be written in two ways"]
fn two_names_that_differ_in_how_a_letter_is_written_are_refused() {
    assert_eq!(
        refused(&[("\u{e9}", 1), ("e\u{301}", 1)]).fault(),
        Fault::Same
    );
}

#[test]
fn a_file_is_not_a_folder_as_well() {
    for (one, other) in [("a", "a/b"), ("a/b", "a"), ("A", "a/b/c"), ("x/y/z", "X/y")] {
        let refusal = refused(&[(one, 1), ("a!", 1), (other, 1)]);
        assert_eq!(refusal.fault(), Fault::Same, "{one} {other}");
        assert_eq!(refusal.at(), Some(other));
    }
    assert!(check([("a/b", 1), ("a/c", 1), ("ab", 1)], &LIMITS).is_ok());
}

#[test]
fn no_error_says_a_name() {
    let refusal = refused(&[("secret\u{1b}", 1)]);
    assert_eq!(
        refusal.to_string(),
        "the name has a backslash or a character that cannot be seen, as some emoji have: rename it"
    );
    assert_eq!(format!("{refusal:?}"), "Refusal(Name(Character))");
}

#[test]
fn the_names_together_have_a_limit() {
    let limits = Limits {
        names: 9,
        ..Limits::default()
    };
    let check = |names: &[&str]| check(names.iter().map(|name| (*name, 0)), &limits);
    // In bytes: `é` has two.
    assert_eq!(check(&["abc", "d/é", "fg"]).unwrap().len(), 3);
    let refusal = check(&["abc", "d/é", "fgh", "i"]).unwrap_err();
    assert_eq!(refusal.fault(), Fault::LongNames { most: 9 });
    assert_eq!(refusal.at(), Some("fgh"));
    assert_eq!(Limits::default().names, 131_072);
}

/// Each folder has to be made, also for files without a byte.
#[test]
fn the_folders_together_have_a_limit() {
    let limits = Limits {
        folders: 3,
        ..Limits::default()
    };
    let check = |names: &[&str]| check(names.iter().map(|name| (*name, 0)), &limits);
    // Each counts once, whatever is in it.
    assert!(check(&["a/b/1", "a/b/2", "a/3", "c/4", "5"]).is_ok());
    let refusal = check(&["a/b/1", "a/b/2", "c/3", "d/4"]).unwrap_err();
    assert_eq!(refusal.fault(), Fault::TooManyFolders { most: 3 });
    assert_eq!(refusal.at(), Some("d/4"));
    let deep = format!("{}x", "a/".repeat(60));
    assert_eq!(
        check(&[&deep]).unwrap_err().fault(),
        Fault::TooManyFolders { most: 3 }
    );
    assert_eq!(Limits::default().folders, 2000);
}
