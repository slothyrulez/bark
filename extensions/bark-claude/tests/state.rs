//! `bark-claude state`, which bark asks for a bug report: the version of Claude Code first, then how bark is set
//! up in it. With a `claude` and a home of its own.

use std::fs;
use std::os::unix::fs::{PermissionsExt as _, symlink};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use bark_client::{STATE_READS, STATE_WITHIN};
use bark_testkit::process::{make_pipe, other_names, run, write_program};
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
        lines(&mut self.asked_by(Path::new("/somewhere/bark")))
    }

    /// For a bark that names itself so.
    fn asked_by(&self, bark: &Path) -> Command {
        let mut command = Command::new(PROGRAM);
        command.arg("--bark").arg(bark).arg("state");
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

/// What it says, line by line, and nothing beside it.
fn lines(state: &mut Command) -> Vec<String> {
    let ran = run(state);
    assert!(ran.status.success(), "{ran:?}");
    assert!(ran.stderr.is_empty(), "{ran:?}");
    let said = String::from_utf8(ran.stdout).unwrap();
    said.lines().map(str::to_owned).collect()
}

/// The hooks as `bark setup` makes them for a bark with this path.
fn hooks(bark: &Path) -> Value {
    let bark = bark.to_str().unwrap();
    // The paths of these tests have only plain letters, or a space and a `'`.
    let quotes = bark.contains(' ');
    let bark = match quotes {
        true => format!("'{}'", bark.replace('\'', r"'\''")),
        false => bark.to_owned(),
    };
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

/// The lines after the version: how the server, the hooks and the rule stand.
fn stands(server: &str, hooks: &str) -> [String; 3] {
    let rule = match hooks {
        TOO_LONG => TOO_LONG,
        "not understood" => hooks,
        _ => "missing",
    };
    [
        format!("Server: {server}"),
        format!("Hooks: {hooks}"),
        format!("Rule for received files: {rule}"),
    ]
}

const THIS: &str = "starts this bark";
const THIS_TOO: &str = "starts this bark, by another path";
const OTHER: &str = "starts another bark than this one";
const MADE: &str = "as `bark setup` makes them";
const MADE_TOO: &str = "as `bark setup` makes them, by another path";
const NOT_MADE: &str = "not as `bark setup` makes them";
const TOO_LONG: &str = "not looked at, the file is too long";

/// A user with a Claude Code, and a bark that has more names than one: through a link, and through a link to
/// its folder. A second name of the file and a copy are other barks.
fn with_names() -> User {
    let user = User::new();
    user.claude("echo '2.1.7 (Claude Code)'");
    for folder in [".claude", "real"] {
        fs::create_dir(user.path(folder)).unwrap();
    }
    write_program(&user.path("real/bark"), "#!/bin/sh\n");
    other_names(&user.path("real/bark"), user.root.path());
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
        let state = lines(&mut self.asked_by(bark));
        assert_eq!(state[0], "agent: 2.1.7");
        state[1..].to_vec()
    }
}

/// Claude Code's files name bark by the path that `setup` was given. The bark that asks for a report may
/// name itself by another one, through a link. It is the same bark, so the report says so, for the server and
/// for the hooks alike, and that the path is another one: `setup` would replace it. Only what can be looked at
/// counts, and only a full path. A second name of the file has no extension beside it, so it is another bark.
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
    // The files name another path of the same file than the bark that asks, in both directions. In the last
    // one, the path in a hook is quoted.
    fs::create_dir(user.path("it's a link")).unwrap();
    symlink(&real, user.path("it's a link/bark")).unwrap();
    for other in ["link/bark", "folder/real/bark", "it's a link/bark"] {
        let other = user.path(other);
        user.has(&other, &other);
        assert_eq!(
            user.after_the_version(&real),
            stands(THIS_TOO, MADE_TOO),
            "{other:?}"
        );
        user.has(&real, &real);
        assert_eq!(
            user.after_the_version(&other),
            stands(THIS_TOO, MADE_TOO),
            "{other:?}"
        );
    }
    // Each file by itself.
    user.has(&user.path("link/bark"), &user.path("folder/real/bark"));
    assert_eq!(user.after_the_version(&real), stands(THIS_TOO, MADE_TOO));
    user.has(&user.path("link/bark"), &real);
    assert_eq!(user.after_the_version(&real), stands(THIS_TOO, MADE));
    user.has(&real, &user.path("link/bark"));
    assert_eq!(user.after_the_version(&real), stands(THIS, MADE_TOO));
    user.has(&user.path("link/bark"), &user.path("copy/bark"));
    assert_eq!(user.after_the_version(&real), stands(THIS_TOO, NOT_MADE));
    user.has(&user.path("copy/bark"), &user.path("link/bark"));
    assert_eq!(user.after_the_version(&real), stands(OTHER, MADE_TOO));

    // A second name, another file, a link to nothing, and a file that is gone.
    for other in ["second/bark", "copy/bark", "gone/bark", "nowhere/bark"] {
        let other = user.path(other);
        user.has(&other, &other);
        let apart = stands(OTHER, NOT_MADE);
        assert_eq!(user.after_the_version(&real), apart, "{other:?}");
        user.has(&real, &real);
        assert_eq!(user.after_the_version(&other), apart, "{other:?}");
    }
    // A path that is not full names no file: Claude Code starts it from the folder of each session.
    user.has(Path::new("real/bark"), Path::new("real/bark"));
    let inside = lines(user.asked_by(&real).current_dir(user.root.path()));
    assert_eq!(inside[1..], stands(OTHER, NOT_MADE));
    // Another program is somebody else's.
    user.has(&user.path("real/dog"), &real);
    let theirs = stands("another server has the name", MADE);
    assert_eq!(user.after_the_version(&real), theirs);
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
    let pipe = |name: &str| make_pipe(&user.path(name));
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

/// A report has a few seconds, and how long a file takes goes by what it holds. So `state` reads less of a
/// file than `setup` does, and says so for a longer one: by its length alone, whatever it holds.
#[test]
fn a_file_that_is_longer_than_a_report_reads_is_not_looked_at() {
    let user = with_names();
    let bark = user.path("real/bark");
    // Longer by so much, with spaces after what it holds: it stays the JSON that it was.
    let longer = |file: &str, by: u64| {
        let file = fs::OpenOptions::new().append(true).open(user.path(file));
        let mut file = file.unwrap();
        let length = file.metadata().unwrap().len();
        let spaces = usize::try_from(STATE_READS + by - length).unwrap();
        std::io::Write::write_all(&mut file, &vec![b' '; spaces]).unwrap();
    };
    let (servers, settings) = (".claude.json", ".claude/settings.json");
    for (long, expected) in [
        (&[][..], stands(THIS, MADE)),
        (&[servers][..], stands(TOO_LONG, MADE)),
        (&[settings][..], stands(THIS, TOO_LONG)),
        (&[servers, settings][..], stands(TOO_LONG, TOO_LONG)),
    ] {
        user.has(&bark, &bark);
        // As long as it may be, it is read.
        for file in [servers, settings] {
            longer(file, 0);
        }
        assert_eq!(user.after_the_version(&bark), stands(THIS, MADE));
        for file in long {
            longer(file, 1);
        }
        let started = Instant::now();
        assert_eq!(user.after_the_version(&bark), expected, "{long:?}");
        assert!(started.elapsed() < Duration::from_secs(5), "{long:?}");
    }
    // Nothing is said about what such a file holds, so not that it turns all hooks off either.
    user.has(&bark, &bark);
    fs::write(user.path(settings), r#"{"disableAllHooks": true}"#).unwrap();
    let off = "All hooks are turned off (`disableAllHooks`).";
    assert_eq!(user.after_the_version(&bark)[3], off);
    longer(settings, 1);
    assert_eq!(user.after_the_version(&bark), stands(THIS, TOO_LONG));
    // A file of nothing is not read to find that out.
    let nothing = fs::File::create(user.path(settings)).unwrap();
    nothing.set_len(STATE_READS + 1).unwrap();
    assert_eq!(user.after_the_version(&bark), stands(THIS, TOO_LONG));
    nothing.set_len(STATE_READS).unwrap();
    assert_eq!(
        user.after_the_version(&bark),
        stands(THIS, "not understood")
    );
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
            "Hooks: not as `bark setup` makes them",
            "Rule for received files: missing"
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
        "Rule for received files: not understood",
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
        assert_eq!(state.len(), 4, "{state:?}");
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
    let mut command = user.asked_by(Path::new("/somewhere/bark"));
    command.current_dir(user.path("project")).env(
        "PATH",
        format!(":{}:/usr/bin:/bin", user.path("bin").display()),
    );
    assert_eq!(lines(&mut command)[0], "agent: 2.1.7");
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

#[test]
fn it_says_how_the_rule_for_received_files_stands() {
    let user = User::new();
    user.claude("echo '2.1.7 (Claude Code)'");
    fs::create_dir(user.path(".claude")).unwrap();
    let root = user.root.path().canonicalize().unwrap();
    let ours = format!("Read(/{}/.local/share/bark/files/**)", root.display());
    let stands = |permissions: Value| {
        let settings = json!({ "permissions": permissions }).to_string();
        fs::write(user.path(".claude/settings.json"), settings).unwrap();
        user.state().pop().unwrap()
    };
    for (permissions, says) in [
        (json!({"allow": [ours]}), "there"),
        (json!({"allow": ["Read(//**)"]}), "missing"),
        (
            json!({"allow": [ours], "deny": ["Read"]}),
            "there, but another rule goes before it",
        ),
        (json!(7), "not understood"),
    ] {
        assert_eq!(
            stands(permissions),
            format!("Rule for received files: {says}")
        );
    }
    let mut asks = user.asked_by(Path::new("/somewhere/bark"));
    let said = lines(asks.env("BARK_DATA_DIR", "/no/a?b"));
    assert_eq!(said[3], "Rule for received files: none, for this path");
}
