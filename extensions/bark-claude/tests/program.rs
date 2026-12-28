//! What `bark-claude` says about itself. bark starts it, so what it does is tested where bark is, and
//! `docs/reference.md` has no part for it.
//!
//! This file is also why the program lies next to `bark` when bark's tests run: for a test run, Cargo builds
//! the program of a package only if the package has a test in `tests/`.

use std::process::Command;

const PROGRAM: &str = env!("CARGO_BIN_EXE_bark-claude");

/// The whole of it: bark asks an extension nothing else until this is exactly what it says.
#[test]
fn it_says_which_version_it_is_and_that_it_is_an_extension_of_bark() {
    let ran = Command::new(PROGRAM).arg("--version").output().unwrap();
    assert!(ran.status.success(), "{ran:?}");
    let version = String::from_utf8(ran.stdout).unwrap();
    let commit = match option_env!("BARK_COMMIT") {
        None | Some("") => String::new(),
        Some(commit) => format!(" ({commit})"),
    };
    let expected = format!(
        "bark-claude {}{commit}\nbark extension 1\n",
        env!("CARGO_PKG_VERSION")
    );
    assert_eq!(version, expected);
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

/// Its hooks wake a session, and this wakes none. bark asks only to hear of one in which they do not.
#[test]
fn it_says_of_which_sessions_it_is_certain_that_no_hook_wakes_them() {
    let asked = |entry: Option<&str>| {
        let mut wake = Command::new(PROGRAM);
        wake.args(["--bark", "/nowhere/bark", "wake", "--ask"]);
        match entry {
            Some(entry) => wake.env("CLAUDE_CODE_ENTRYPOINT", entry),
            None => wake.env_remove("CLAUDE_CODE_ENTRYPOINT"),
        };
        wake.output().unwrap().status.code()
    };
    for entry in ["sdk-ts", "sdk-py", "claude-vscode"] {
        assert_eq!(asked(Some(entry)), Some(3), "{entry}");
    }
    // `claude -p` ends by itself, and one that says nothing may be anything.
    for entry in [Some("cli"), Some("sdk-cli"), Some(""), None] {
        assert_eq!(asked(entry), Some(1), "{entry:?}");
    }
}
