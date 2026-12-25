//! What bark hands over to the program next to it, and how. The tests of `bark setup` and of the hooks use the
//! real `bark-claude`; here a stand-in says what reached it.

use std::fs;
use std::io::Write as _;
use std::process::{Command, Stdio};

use bark_testkit::process::{copy_program, output, write_program};

const BARK: &str = env!("CARGO_BIN_EXE_bark");

/// Notes what it was started with, and ends as no real one does.
const NOTES: &str = r#"#!/bin/sh
here=$(dirname "$0")
echo "$$" > "$here/pid"
printf '%s\n' "$@" > "$here/args"
cat > "$here/stdin"
echo 'to stdout'
echo 'to stderr' >&2
exit 7
"#;

/// Claude Code knows a hook by its process, and takes what it prints and how it ends as the hook's answer. And
/// the settings files that exist name these commands. Only `setup` alone is a child: of how that ends, bark
/// keeps two numbers to itself. And it gets nothing to read: it is asked, and answers.
#[test]
fn the_extension_of_claude_code_takes_the_place_of_bark_with_all_that_bark_got() {
    let folder = tempfile::tempdir().unwrap();
    let folder = folder.path().canonicalize().unwrap();
    let bark = folder.join("bark");
    copy_program(BARK.as_ref(), &bark);
    write_program(&folder.join("bark-claude"), NOTES);
    let read = |name: &str| fs::read_to_string(folder.join(name)).unwrap();
    for args in [
        &["hook", "wait"][..],
        &["hook", "unread"],
        &["setup"],
        &["setup", "--write"],
        &["setup", "--remove"],
    ] {
        let mut command = Command::new(&bark);
        command.args(args).stdin(Stdio::piped());
        let mut child = command
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let (pid, mut stdin) = (child.id(), child.stdin.take().unwrap());
        stdin.write_all(b"{\"session_id\":\"one\"}\n").unwrap();
        drop(stdin);
        let ran = output(child);

        let got = ["--bark", bark.to_str().unwrap()];
        let got: Vec<_> = got.iter().chain(args).copied().collect();
        assert_eq!(read("args").lines().collect::<Vec<_>>(), got);
        // The same process, not a child of it.
        let same = read("pid").trim() == pid.to_string();
        assert_eq!(same, args != ["setup"], "{args:?}");
        let given = match args {
            ["setup"] => "",
            _ => "{\"session_id\":\"one\"}\n",
        };
        assert_eq!(read("stdin"), given, "{args:?}");
        assert_eq!(ran.status.code(), Some(7), "{args:?}");
        assert_eq!(ran.stdout, b"to stdout\n", "{args:?}");
        assert_eq!(ran.stderr, b"to stderr\n", "{args:?}");
    }
}
