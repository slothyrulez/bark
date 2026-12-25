//! What `bark-claude` says about itself. bark starts it, so what it does is tested where bark is, and
//! `docs/reference.md` has no part for it.
//!
//! This file is also why the program lies next to `bark` when bark's tests run: for a test run, Cargo builds
//! the program of a package only if the package has a test in `tests/`.

use std::process::Command;

const PROGRAM: &str = env!("CARGO_BIN_EXE_bark-claude");

#[test]
fn it_says_which_version_it_is() {
    let ran = Command::new(PROGRAM).arg("--version").output().unwrap();
    assert!(ran.status.success(), "{ran:?}");
    let version = String::from_utf8(ran.stdout).unwrap();
    let expected = format!("bark-claude {}", env!("CARGO_PKG_VERSION"));
    assert!(version.starts_with(&expected), "{version}");
}

#[test]
fn without_a_command_it_says_what_it_has_and_that_bark_starts_it() {
    let ran = Command::new(PROGRAM).output().unwrap();
    let help = String::from_utf8(ran.stderr).unwrap();
    for part in [
        "bark starts it, not you",
        "hook",
        "setup",
        "state",
        "--bark",
    ] {
        assert!(help.contains(part), "{part}: {help}");
    }
    // Not 2: as a hook of Claude Code it would reject every prompt of the user.
    assert_eq!(ran.status.code(), Some(1));
}
