//! What the setups of the extensions have in common.

use std::path::{Path, PathBuf};

use bark_client::setup::{Change, full, is_bark, not_written};

#[test]
fn the_options_say_what_is_asked_for() {
    assert_eq!(Change::of(false, false, false), Change::Show);
    assert_eq!(
        Change::of(true, false, false),
        Change::Write { wake: false }
    );
    assert_eq!(Change::of(true, false, true), Change::Write { wake: true });
    assert_eq!(Change::of(false, true, false), Change::Remove);
}

#[test]
fn bark_is_known_by_the_name_of_the_program_alone() {
    for is in ["bark", "/opt/bark", "/somewhere else/bark"] {
        assert!(is_bark(is), "{is}");
    }
    for is_not in ["", "/", "/opt/bark-pi", "/bark/other", "bark.old", "Bark"] {
        assert!(!is_bark(is_not), "{is_not}");
    }
}

#[test]
fn only_a_full_path_names_a_folder() {
    assert_eq!(full("HOME", "/home/me"), Ok(PathBuf::from("/home/me")));
    for path in ["", "me", "./me", "~/me"] {
        let why = "HOME is not a full path, so nothing changed";
        assert_eq!(full("HOME", path), Err(why.into()), "{path}");
    }
}

#[test]
fn a_file_of_somebody_else_stays_and_is_said() {
    let blocker = not_written(Path::new("/pi/bark.js"));
    assert_eq!(
        blocker.refusal(),
        "/pi/bark.js is not as bark writes it, so nothing changed: move it out of that folder, and then run this again"
    );
    assert_eq!(
        blocker.stays(),
        "/pi/bark.js is not as bark writes it and stays: take it out by hand if it shall go.\n"
    );
}
