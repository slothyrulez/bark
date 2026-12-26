//! `bark-claude state`, which bark asks for a bug report: the version of Claude Code first, then how bark is set
//! up in it. With a `claude` and a home of its own.

use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::path::PathBuf;
use std::process::Command;

use bark_testkit::process::{run, write_program};
use tempfile::TempDir;

const PROGRAM: &str = env!("CARGO_BIN_EXE_bark-claude");

struct User {
    root: TempDir,
}

impl User {
    fn new() -> Self {
        let user = Self {
            root: tempfile::tempdir().unwrap(),
        };
        fs::create_dir(user.path("bin")).unwrap();
        user
    }

    fn path(&self, name: &str) -> PathBuf {
        self.root.path().join(name)
    }

    /// With this as its `claude`.
    fn claude(&self, does: &str) {
        write_program(&self.path("bin/claude"), &format!("#!/bin/sh\n{does}\n"));
    }

    /// What it says, line by line. It never fails for what Claude Code does.
    fn state(&self) -> Vec<String> {
        said(&mut self.command())
    }

    fn command(&self) -> Command {
        let mut command = Command::new(PROGRAM);
        command.args(["--bark", "/somewhere/bark", "state"]);
        command
            .env(
                "PATH",
                format!("{}:/usr/bin:/bin", self.path("bin").display()),
            )
            .env("HOME", self.root.path())
            .env_remove("CLAUDE_CONFIG_DIR");
        command
    }
}

fn said(command: &mut Command) -> Vec<String> {
    let ran = run(command);
    assert!(ran.status.success(), "{ran:?}");
    assert!(ran.stderr.is_empty(), "{ran:?}");
    let said = String::from_utf8(ran.stdout).unwrap();
    said.lines().map(str::to_owned).collect()
}

#[test]
fn it_says_the_version_of_claude_code_first_and_then_how_bark_is_set_up() {
    let user = User::new();
    user.claude("echo '2.1.7 (Claude Code)'");
    assert_eq!(
        user.state(),
        [
            "agent: 2.1.7",
            "Server: missing",
            "Hooks: not as `bark setup` makes them"
        ]
    );
}

/// A report is asked for where somebody stands, which may be the repository of somebody else. A `claude` that
/// lies there is not theirs, and it is not started: only a full path on the PATH names one.
#[test]
fn a_claude_in_the_folder_where_this_runs_is_not_asked() {
    let user = User::new();
    fs::create_dir(user.path("project")).unwrap();
    // Without `touch`: the PATH of these runs has no folder of the system.
    let theirs = "#!/bin/sh\n: > started\necho '9.9.9 (Claude Code)'\n";
    write_program(&user.path("project/claude"), theirs);
    let agent = |path: &str| {
        let mut command = Command::new(PROGRAM);
        command.args(["--bark", "/somewhere/bark", "state"]);
        command
            .current_dir(user.path("project"))
            .env("PATH", path)
            .env("HOME", user.root.path())
            .env_remove("CLAUDE_CONFIG_DIR");
        let ran = run(&mut command);
        assert!(ran.status.success(), "{ran:?}");
        let said = String::from_utf8(ran.stdout).unwrap();
        said.lines().next().unwrap().to_owned()
    };
    for path in ["", ":", ".:/nowhere", ":/nowhere:"] {
        assert_eq!(agent(path), "agent: not found", "{path:?}");
    }
    // With one that a full path names, that one is asked, wherever it comes in the PATH.
    user.claude("echo '2.1.7 (Claude Code)'");
    let path = format!(":.:{}", user.path("bin").display());
    assert_eq!(agent(&path), "agent: 2.1.7");
    assert!(!user.path("project/started").exists());
}

/// An error of a file names its path and what was found in it. The report gets a sentence in its place.
#[test]
fn files_of_claude_code_that_cannot_be_read_are_not_shown() {
    let user = User::new();
    user.claude("echo '2.1.7 (Claude Code)'");
    fs::create_dir(user.path(".claude")).unwrap();
    fs::write(user.path(".claude.json"), "{\"zebra\": SECRETWORD").unwrap();
    fs::write(user.path(".claude/settings.json"), "[\"SECRETWORD\"]").unwrap();
    let state = [
        "agent: 2.1.7",
        "Server: not understood",
        "Hooks: not understood",
    ];
    assert_eq!(user.state(), state);
}

/// Only a number goes on. What else Claude Code prints is its own text, and bark would have to hide it.
#[test]
fn a_claude_that_hangs_or_says_something_else_holds_up_nothing() {
    let user = User::new();
    for (does, agent) in [
        ("echo zebra 1.2.3", "says nothing"),
        ("echo 2.x", "says nothing"),
        ("true", "says nothing"),
        ("echo '2.1.7 (Claude Code)'; exit 1", "2.1.7"),
        ("echo '2.2.0-beta.1 (Claude Code)'", "2.2.0-beta.1"),
        // A number alone is not its line, whatever comes after it.
        ("echo 2.1.7", "says nothing"),
        ("echo 10.77.12; echo '2.1.7 (Claude Code)'", "2.1.7"),
        // Of 1000 bytes that are read, these are the last: the line went on, and is not taken for a whole one.
        (
            "head -c 980 /dev/zero | tr '\\0' x; echo; echo '2.1.7 (Claude Code) zebra'",
            "says nothing",
        ),
        (
            "head -c 980 /dev/zero | tr '\\0' x; echo; printf '2.1.7 (Claude Code)'",
            "2.1.7",
        ),
        (
            "head -c 981 /dev/zero | tr '\\0' x; echo; echo '2.1.7 (Claude Code)'",
            "says nothing",
        ),
        // Only its own line, whole. A number somewhere may be anything, such as the address of a machine.
        ("echo '2.1.7 zebra'", "says nothing"),
        ("echo '2.1.7 (Claude Code) zebra'", "says nothing"),
        ("echo 192.0.2.77", "says nothing"),
        ("echo '192.0.2.77 (Claude Code)'", "says nothing"),
        ("echo '1.2-192.0.2.77 (Claude Code)'", "says nothing"),
        (
            "echo 'proxy 192.0.2.77'; echo '2.1.7 (Claude Code)'",
            "2.1.7",
        ),
        ("echo 192.0.2.77; echo '2.1.7 (Claude Code)'", "2.1.7"),
        ("exec sleep 60", "does not answer"),
    ] {
        user.claude(does);
        let state = user.state();
        assert_eq!(state[0], format!("agent: {agent}"), "{does}");
        assert_eq!(state.len(), 3, "{state:?}");
    }
    // It is there, and what is missing is the program that it is written for. Not an empty file: a Mac takes
    // one for a script of the shell, and starts it.
    write_program(&user.path("bin/claude"), "#!/nowhere/none\n");
    assert_eq!(user.state()[0], "agent: does not start");
    // One that this user may not run is passed over, as the system does it.
    let nobody = fs::Permissions::from_mode(0o600);
    fs::set_permissions(user.path("bin/claude"), nobody).unwrap();
    assert_eq!(user.state()[0], "agent: not found");
    fs::remove_file(user.path("bin/claude")).unwrap();
    assert_eq!(user.state()[0], "agent: not found");
}

/// Also with a child that has its output open.
#[test]
fn it_leaves_no_process_behind() {
    let user = User::new();
    let note = user.path("child");
    for (does, agent) in [
        (
            "sleep 61 & echo $! > CHILD; echo '2.1.7 (Claude Code)'",
            "2.1.7",
        ),
        ("sleep 61 & echo $! > CHILD; wait", "does not answer"),
    ] {
        user.claude(&does.replace("CHILD", note.to_str().unwrap()));
        assert_eq!(user.state()[0], format!("agent: {agent}"));
        let child = fs::read_to_string(&note).unwrap().trim().parse().unwrap();
        let child = rustix::process::Pid::from_raw(child).unwrap();
        bark_testkit::wait::poll_until("the child is gone", || {
            rustix::process::test_kill_process(child).is_err()
        });
    }
}

/// As for setup: a `claude` that is a script finds its interpreter on the PATH, and never in the folder where
/// somebody stands.
#[test]
fn claude_is_not_asked_from_the_folder_where_somebody_stands() {
    let user = User::new();
    let claude = "#!/usr/bin/env zebra-node\necho '2.1.7 (Claude Code)'\n";
    write_program(&user.path("bin/claude"), claude);
    write_program(
        &user.path("bin/zebra-node"),
        "#!/bin/sh\nexec /bin/sh \"$@\"\n",
    );
    fs::create_dir(user.path("project")).unwrap();
    let planted = "#!/bin/sh\necho '6.6.6 (Claude Code)'\n";
    write_program(&user.path("project/zebra-node"), planted);
    let mut command = user.command();
    command.current_dir(user.path("project")).env(
        "PATH",
        format!(":{}:/usr/bin:/bin", user.path("bin").display()),
    );
    assert_eq!(said(&mut command)[0], "agent: 2.1.7");
}

/// The older file of Claude Code for its servers counts where it is there, as in setup.
#[test]
fn it_looks_for_the_server_where_claude_code_keeps_it() {
    let user = User::new();
    fs::create_dir(user.path(".claude")).unwrap();
    let server = r#"{"mcpServers":{"bark":{"command":"/somewhere/bark","args":["mcp"]}}}"#;
    fs::write(user.path(".claude.json"), server).unwrap();
    assert_eq!(user.state()[1], "Server: starts this bark");
    fs::write(user.path(".claude/.config.json"), r#"{"numStartups":3}"#).unwrap();
    assert_eq!(user.state()[1], "Server: missing");
}
