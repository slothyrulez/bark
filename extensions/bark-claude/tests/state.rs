//! `bark-claude state`, which bark asks for a bug report: the version of Claude Code first, then how bark is set
//! up in it. With a `claude` and a home of its own.

use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use bark_client::STATE_WITHIN;
use bark_testkit::process::{run, write_program};
use serde_json::{Value, json};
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
        self.asked_by(Path::new("/somewhere/bark"))
    }

    /// The same, for a bark that names itself so.
    fn asked_by(&self, bark: &Path) -> Vec<String> {
        let mut command = Command::new(PROGRAM);
        command.arg("--bark").arg(bark).arg("state");
        command
            .env(
                "PATH",
                format!("{}:/usr/bin:/bin", self.path("bin").display()),
            )
            .env("HOME", self.root.path())
            .env_remove("CLAUDE_CONFIG_DIR");
        let ran = run(&mut command);
        assert!(ran.status.success(), "{ran:?}");
        assert!(ran.stderr.is_empty(), "{ran:?}");
        let said = String::from_utf8(ran.stdout).unwrap();
        said.lines().map(str::to_owned).collect()
    }
}

/// The hooks as `bark setup` makes them for a bark with this path, which has only plain letters.
fn hooks(bark: &Path) -> Value {
    let bark = bark.to_str().unwrap();
    let wait = json!({
        "type": "command",
        "command": format!("{bark} hook wait"),
        "asyncRewake": true,
        "rewakeMessage": "Nothing failed. This is news from bark:",
        "rewakeSummary": "bark: news",
        "timeout": 604_800,
    });
    let unread = json!({"type": "command", "command": format!("{bark} hook unread")});
    json!({
        "SessionStart": [{"hooks": [wait]}],
        "Stop": [{"hooks": [wait]}],
        "UserPromptSubmit": [{"hooks": [unread, wait]}],
    })
}

/// The lines after the version: how the server and the hooks stand.
fn stands(server: &str, hooks: &str) -> [String; 2] {
    [format!("Server: {server}"), format!("Hooks: {hooks}")]
}

const THIS: &str = "starts this bark";
const OTHER: &str = "starts another bark than this one";
const MADE: &str = "as `bark setup` makes them";
const NOT_MADE: &str = "not as `bark setup` makes them";

/// A user with a Claude Code, and a bark that has more names than one: through a link, through a link to
/// its folder, and as a second name of the file. A copy is another file.
fn with_names() -> User {
    let user = User::new();
    user.claude("echo '2.1.7 (Claude Code)'");
    fs::create_dir(user.path(".claude")).unwrap();
    for folder in ["real", "link", "second", "copy", "gone", "folder"] {
        fs::create_dir(user.path(folder)).unwrap();
    }
    write_program(&user.path("real/bark"), "#!/bin/sh\n");
    symlink(user.path("real/bark"), user.path("link/bark")).unwrap();
    symlink(user.path("real"), user.path("folder/real")).unwrap();
    fs::hard_link(user.path("real/bark"), user.path("second/bark")).unwrap();
    fs::copy(user.path("real/bark"), user.path("copy/bark")).unwrap();
    symlink(user.path("nowhere/bark"), user.path("gone/bark")).unwrap();
    user
}

impl User {
    /// With a server in Claude Code that starts this bark, and with the hooks of that one.
    fn has(&self, server: &Path, hooks_of: &Path) {
        // Not through a link that a test put there.
        for file in [".claude.json", ".claude/settings.json"] {
            let _ = fs::remove_file(self.path(file));
        }
        let server = json!({"type": "stdio", "command": server, "args": ["mcp"], "env": {}});
        let servers = json!({"mcpServers": {"bark": server}});
        fs::write(self.path(".claude.json"), servers.to_string()).unwrap();
        let settings = json!({"model": "opus", "hooks": hooks(hooks_of)});
        fs::write(self.path(".claude/settings.json"), settings.to_string()).unwrap();
    }

    fn after_the_version(&self, bark: &Path) -> Vec<String> {
        let state = self.asked_by(bark);
        assert_eq!(state[0], "agent: 2.1.7");
        state[1..].to_vec()
    }
}

/// Claude Code's files name bark by the path that `setup` was given. The bark that asks for a report may
/// name itself by another one: through a link, or by a second name of the file. It is the same bark, so the
/// report says so, for the server and for the hooks alike. Only what can be looked at counts, and only a
/// full path.
#[test]
fn files_that_name_this_bark_by_another_path_are_of_this_bark() {
    let user = with_names();
    let real = user.path("real/bark");
    // By the same text, wherever the file is, and also when it is gone.
    for bark in ["real/bark", "gone/bark", "nowhere/bark"] {
        let bark = user.path(bark);
        user.has(&bark, &bark);
        assert_eq!(
            user.after_the_version(&bark),
            stands(THIS, MADE),
            "{bark:?}"
        );
    }
    // The files name another path of the same file than the bark that asks, in both directions.
    for other in ["link/bark", "folder/real/bark", "second/bark"] {
        let other = user.path(other);
        user.has(&other, &other);
        assert_eq!(
            user.after_the_version(&real),
            stands(THIS, MADE),
            "{other:?}"
        );
        user.has(&real, &real);
        assert_eq!(
            user.after_the_version(&other),
            stands(THIS, MADE),
            "{other:?}"
        );
    }
    // Each file by itself.
    user.has(&user.path("link/bark"), &user.path("second/bark"));
    assert_eq!(user.after_the_version(&real), stands(THIS, MADE));
    user.has(&user.path("link/bark"), &user.path("copy/bark"));
    assert_eq!(user.after_the_version(&real), stands(THIS, NOT_MADE));
    user.has(&user.path("copy/bark"), &user.path("link/bark"));
    assert_eq!(user.after_the_version(&real), stands(OTHER, MADE));

    // Another file, a link to nothing, and a file that is gone.
    for other in ["copy/bark", "gone/bark", "nowhere/bark"] {
        let other = user.path(other);
        user.has(&other, &other);
        let apart = stands(OTHER, NOT_MADE);
        assert_eq!(user.after_the_version(&real), apart, "{other:?}");
        user.has(&real, &real);
        assert_eq!(user.after_the_version(&other), apart, "{other:?}");
    }
    // A path that is not full names no file: Claude Code starts it from the folder of each session.
    user.has(Path::new("real/bark"), Path::new("real/bark"));
    let mut command = Command::new(PROGRAM);
    command.arg("--bark").arg(&real).arg("state");
    command
        .current_dir(user.root.path())
        .env("PATH", user.path("bin"))
        .env("HOME", user.root.path())
        .env_remove("CLAUDE_CONFIG_DIR");
    let said = String::from_utf8(run(&mut command).stdout).unwrap();
    let apart = format!("agent: 2.1.7\nServer: {OTHER}\nHooks: {NOT_MADE}\n");
    assert_eq!(said, apart);
}

/// The hooks are bark's as a whole, for one path. Two names of the file among them are not what `bark setup`
/// makes, and neither are hooks of this bark with one of another bark beside them.
#[test]
fn hooks_that_name_two_barks_are_not_as_setup_makes_them() {
    let user = with_names();
    let real = user.path("real/bark");
    for other in ["link/bark", "copy/bark"] {
        let mut mixed = hooks(&real);
        mixed["Stop"] = hooks(&user.path(other))["Stop"].clone();
        let settings = json!({ "hooks": mixed });
        fs::write(user.path(".claude/settings.json"), settings.to_string()).unwrap();
        for bark in ["real/bark", "link/bark", "second/bark"] {
            let state = user.after_the_version(&user.path(bark));
            assert_eq!(state, stands("missing", NOT_MADE), "{other} {bark}");
        }
    }
}

/// Nothing may wait for a report, and nothing may be read without an end: a pipe under the name of a file
/// of Claude Code never ends, and neither does a link to one.
#[test]
fn what_is_no_file_holds_up_nothing() {
    let user = with_names();
    let pipe = |name: &str| {
        let made = Command::new("mkfifo").arg(user.path(name)).status();
        assert!(made.unwrap().success());
    };
    pipe("pipe");
    for (servers, settings) in [(true, false), (false, true), (true, true)] {
        let files = [
            (servers, ".claude.json"),
            (settings, ".claude/settings.json"),
        ];
        user.has(&user.path("real/bark"), &user.path("real/bark"));
        for (is_pipe, file) in files {
            if is_pipe {
                fs::remove_file(user.path(file)).unwrap();
                symlink(user.path("pipe"), user.path(file)).unwrap();
            }
        }
        // Nobody writes to the pipe, so whoever opens it waits.
        let started = Instant::now();
        let state = user.after_the_version(&user.path("real/bark"));
        let server = if servers { "not understood" } else { THIS };
        let hooks = if settings { "not understood" } else { MADE };
        assert_eq!(state, stands(server, hooks));
        assert!(started.elapsed() < Duration::from_secs(5));
    }
    // The pipe itself, and a folder.
    fs::remove_file(user.path(".claude.json")).unwrap();
    pipe(".claude.json");
    fs::remove_file(user.path(".claude/settings.json")).unwrap();
    fs::create_dir(user.path(".claude/settings.json")).unwrap();
    let state = user.after_the_version(&user.path("real/bark"));
    assert_eq!(state, stands("not understood", "not understood"));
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
    fs::write(user.path("bin/claude"), "").unwrap();
    assert_eq!(user.state()[0], "agent: does not start");
    fs::remove_file(user.path("bin/claude")).unwrap();
    assert_eq!(user.state()[0], "agent: not found");
}

/// bark waits 10 seconds for all of `state`, and the page for extensions gives an extension 9 of them. Claude
/// Code is asked once, and the longest way is that it gives no answer.
#[test]
fn a_claude_that_hangs_is_done_within_what_bark_allows() {
    let user = User::new();
    user.claude("exec sleep 60");
    let started = Instant::now();
    assert_eq!(user.state()[0], "agent: does not answer");
    let took = started.elapsed();
    assert!(took <= STATE_WITHIN, "{took:?}");
    // It did wait.
    assert!(took >= Duration::from_secs(2), "{took:?}");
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
