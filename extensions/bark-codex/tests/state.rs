//! `bark-codex state`, which bark asks for a bug report: the version of Codex first, then how bark's server
//! stands there, in sentences of its own. With a `codex` and a home of its own.

use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::time::{Duration, Instant};

use bark_client::STATE_WITHIN;
use bark_testkit::process::{copy_program, other_names, run, write_program};
use tempfile::TempDir;

const PROGRAM: &str = env!("CARGO_BIN_EXE_bark-codex");
/// The last line of Codex when it has no server `bark`.
const NO_SERVER: &str = "Error: No MCP server named 'bark' found.";
const MISSING: &str = "echo \"Error: No MCP server named 'bark' found.\" >&2; exit 1";
const VERSION: &str = "echo 'codex-cli 0.180.0'";

struct User {
    root: TempDir,
}

impl User {
    fn new() -> Self {
        let user = Self {
            // In the real place: the temporary folder may be a link, as on a Mac, and a program names itself
            // by its real path.
            root: tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap(),
        };
        fs::create_dir(user.path("bin")).unwrap();
        fs::create_dir(user.path(".codex")).unwrap();
        user
    }

    fn path(&self, name: &str) -> PathBuf {
        self.root.path().join(name)
    }

    /// The bark that asks. Nothing looks whether it is there.
    fn bark(&self) -> String {
        self.path("bin/bark")
            .into_os_string()
            .into_string()
            .unwrap()
    }

    /// With a `codex` that says this for its version and this about its server `bark`, and notes where and how
    /// it was started.
    fn codex(&self, version: &str, server: &str) {
        let does = format!(
            "#!/bin/sh\necho \"$PWD: $*\" >> \"$HOME/calls\"\ncase \"$1\" in\n--version)\n{version}\n;;\n\
            mcp)\n{server}\n;;\nesac\n"
        );
        write_program(&self.path("bin/codex"), &does);
    }

    /// With this server as Codex prints it.
    fn serves(&self, command: &str, enabled: bool, env: &str) {
        let server = format!(
            r#"{{"name":"bark","enabled":{enabled},"transport":{{"type":"stdio","command":"{command}","args":["mcp"],"env":{env}}}}}"#
        );
        self.codex(
            "echo 'codex-cli 0.180.0'",
            &format!("cat <<'END'\n{server}\nEND"),
        );
    }

    fn command(&self) -> Command {
        self.asked_by(&self.bark())
    }

    /// For a bark that names itself so.
    fn asked_by(&self, bark: &str) -> Command {
        let mut command = Command::new(PROGRAM);
        command.args(["--bark", bark, "state"]);
        command
            .env(
                "PATH",
                format!("{}:/usr/bin:/bin", self.path("bin").display()),
            )
            .env("HOME", self.root.path())
            .env_remove("CODEX_HOME");
        command
    }

    /// What it says. It never fails for what Codex does, and says nothing beside it.
    fn state(&self) -> String {
        said(&mut self.command())
    }

    fn calls(&self) -> String {
        fs::read_to_string(self.path("calls")).unwrap_or_default()
    }
}

fn said(command: &mut Command) -> String {
    let ran = run(command);
    assert!(ran.status.success(), "{ran:?}");
    assert!(ran.stderr.is_empty(), "{ran:?}");
    String::from_utf8(ran.stdout).unwrap()
}

/// It is there, and what is missing is the program that it is written for.
#[test]
fn a_codex_without_its_interpreter_does_not_start() {
    let user = User::new();
    write_program(&user.path("bin/codex"), "#!/nowhere/none\n");
    assert_eq!(user.state(), "agent: does not start\n");
}

/// Every machine gets every extension, so this is the usual case.
#[test]
fn without_codex_it_says_so_and_nothing_else() {
    let user = User::new();
    assert_eq!(user.state(), "agent: not found\n");
}

#[test]
fn it_says_the_version_of_codex_and_how_the_server_of_bark_stands() {
    let user = User::new();
    user.codex("echo 'codex-cli 0.180.0'", MISSING);
    assert_eq!(
        user.state(),
        "agent: 0.180.0\nServer: missing\nWaking: off\n"
    );
    // Asked from the root: in the folder of a project, Codex would answer with the settings of that project.
    assert_eq!(user.calls(), "/: --version\n/: mcp get bark --json\n");

    let bark = user.bark();
    for (command, enabled, env, stands) in [
        (bark.as_str(), true, "null", "starts this bark"),
        (&bark, false, "null", "starts this bark, turned off"),
        (
            "/etc/bark",
            true,
            "null",
            "starts another bark than this one",
        ),
        (
            &bark,
            true,
            r#"{"CODEX_HOME":"/other"}"#,
            "starts another bark than this one",
        ),
        (
            "/usr/bin/other",
            true,
            "null",
            "another server has the name",
        ),
    ] {
        user.serves(command, enabled, env);
        assert_eq!(
            user.state(),
            format!("agent: 0.180.0\nServer: {stands}\nWaking: off\n")
        );
    }
    // Where Codex is kept elsewhere, the entry names that place.
    user.serves(&bark, true, r#"{"CODEX_HOME":"/other"}"#);
    let elsewhere = said(user.command().env("CODEX_HOME", "/other"));
    assert_eq!(
        elsewhere,
        "agent: 0.180.0\nServer: starts this bark\nWaking: off\n"
    );
    let nowhere = said(user.command().env("CODEX_HOME", "other"));
    assert_eq!(
        nowhere,
        "agent: 0.180.0\nServer: not understood\nWaking: not understood\n"
    );
}

/// The entry names bark by the path that `setup` was given. The bark that asks for a report may name itself by
/// another one, through a link. It is the same bark, so the report says so, and that the path is another one:
/// `setup` would replace it. Only what can be looked at counts, and only a full path. A second name of the file
/// has no extension beside it, so it is another bark.
#[test]
fn an_entry_that_names_this_bark_by_another_path_starts_this_bark() {
    let user = User::new();
    let real = user.bark();
    write_program(&user.path("bin/bark"), "#!/bin/sh\n");
    other_names(&user.path("bin/bark"), user.root.path());
    let state = |bark: &str| said(&mut user.asked_by(bark));
    let stands = |stands: &str| format!("agent: 0.180.0\nServer: {stands}\nWaking: off\n");
    let path = |name: &str| user.path(name).into_os_string().into_string().unwrap();

    for other in ["link/bark", "folder/bin/bark"] {
        let other = path(other);
        user.serves(&other, true, "null");
        let too = stands("starts this bark, by another path");
        assert_eq!(state(&real), too, "{other}");
        user.serves(&other, false, "null");
        let off = stands("starts this bark, by another path, turned off");
        assert_eq!(state(&real), off, "{other}");
        // The place of Codex is compared as before.
        user.serves(&other, true, r#"{"CODEX_HOME":"/other"}"#);
        let apart = stands("starts another bark than this one");
        assert_eq!(state(&real), apart, "{other}");
        // And the other way round.
        user.serves(&real, true, "null");
        assert_eq!(state(&other), too, "{other}");
    }
    // By the same text also where there is no file, or a link to nothing.
    for same in ["gone/bark", "nowhere/bark"] {
        let same = path(same);
        user.serves(&same, true, "null");
        assert_eq!(state(&same), stands("starts this bark"), "{same}");
    }
    // A second name, another file, a link to nothing, a file that is gone.
    for other in ["second/bark", "copy/bark", "gone/bark", "nowhere/bark"] {
        let other = path(other);
        let apart = stands("starts another bark than this one");
        user.serves(&other, true, "null");
        assert_eq!(state(&real), apart, "{other}");
        user.serves(&real, true, "null");
        assert_eq!(state(&other), apart, "{other}");
    }
    // A path that is not full names no file: Codex starts it from the folder of each session.
    user.serves("bin/bark", true, "null");
    let inside = said(user.asked_by(&real).current_dir(user.root.path()));
    assert_eq!(inside, stands("starts another bark than this one"));
    user.serves(&real, true, "null");
    let inside = said(user.asked_by("bin/bark").current_dir(user.root.path()));
    assert_eq!(inside, stands("starts another bark than this one"));
}

/// Somebody may start it by hand where no bark lies beside it. Then no entry is this bark's, and it still says
/// how things stand.
#[test]
fn without_a_bark_every_entry_is_another_bark_s() {
    let user = User::new();
    fs::create_dir(user.path("alone")).unwrap();
    let alone = user.path("alone/bark-codex");
    copy_program(PROGRAM.as_ref(), &alone);
    let state = || {
        let mut asks = Command::new(&alone);
        let path = format!("{}:/usr/bin:/bin", user.path("bin").display());
        asks.arg("state").env("PATH", path);
        asks.env("HOME", user.root.path()).env_remove("CODEX_HOME");
        said(&mut asks)
    };
    let stands = |stands: &str| format!("agent: 0.180.0\nServer: {stands}\nWaking: off\n");
    user.serves(&user.bark(), true, "null");
    assert_eq!(state(), stands("starts another bark than this one"));
    user.codex(VERSION, MISSING);
    assert_eq!(state(), stands("missing"));
}

/// Codex says in the last line of its errors that it has no server `bark`. Where it wrote more than is kept,
/// the last line that was kept is not its last line, and says nothing about that.
#[test]
fn a_last_line_that_is_not_the_last_one_of_codex_says_nothing() {
    let user = User::new();
    // Codex writes so many letters, a line end and these lines about an error, and fails.
    let stands_after = |letters: usize, lines: &[&str]| {
        let lines: String = lines
            .iter()
            .map(|line| format!(" echo \"{line}\";"))
            .collect();
        let server =
            format!("{{ head -c {letters} /dev/zero | tr '\\0' x; echo;{lines} }} >&2; exit 1");
        user.codex(VERSION, &server);
        user.state()
    };
    let (understood, missing, fails) = ("not understood", "missing", "Codex fails");
    let stands = |stands: &str| format!("agent: 0.180.0\nServer: {stands}\nWaking: off\n");
    // The line ends exactly where the 16 KiB end.
    let before = 16 * 1024 - NO_SERVER.len() - 2;
    // Something else comes after it.
    let broken = "Error: it is there, but broken";
    assert_eq!(
        stands_after(before, &[NO_SERVER, broken]),
        stands(understood)
    );
    // A long error that does not have the line at that place: what Codex said at its end is not known, and
    // it may have been just that.
    assert_eq!(
        stands_after(20_000, &["Error: something"]),
        stands(understood)
    );
    // With nothing after it, it is the last line.
    assert_eq!(stands_after(before, &[NO_SERVER]), stands(missing));
    // A short error is whole: Codex failed.
    assert_eq!(stands_after(0, &["Error: something"]), stands(fails));
}

/// Codex prints the variables of an entry in full, and repeats its files in its errors. bark hides words that it
/// does not know, but a report is no place to rely on that: nothing of Codex's answer leaves this program.
#[test]
fn nothing_that_codex_prints_is_in_it() {
    let user = User::new();
    let bark = user.bark();
    user.serves(&bark, true, r#"{"TOKEN":"SECRETWORD"}"#);
    assert_eq!(
        user.state(),
        "agent: 0.180.0\nServer: starts this bark\nWaking: off\n"
    );
    for (server, stands) in [
        (
            r#"echo '{"env":{"TOKEN":"SECRETWORD"},}'"#,
            "not understood",
        ),
        (r#"echo '"SECRETWORD"'"#, "not understood"),
        (
            r#"echo '{"enabled":true,"transport":{"type":"SECRETWORD"}}'"#,
            "another server has the name",
        ),
        (
            "echo SECRETWORD; echo SECRETWORD >&2; exit 1",
            "Codex fails",
        ),
    ] {
        user.codex(
            "echo SECRETWORD; echo 'codex-cli 0.180.0'; echo SECRETWORD >&2",
            server,
        );
        assert_eq!(
            user.state(),
            format!("agent: 0.180.0\nServer: {stands}\nWaking: off\n")
        );
    }
}

/// Only Codex's own sentence for it means that there is no server. After any other failure, `setup` would not
/// take the server for missing either.
#[test]
fn a_codex_that_fails_is_told_from_one_without_bark() {
    let user = User::new();
    let sentence = "Error: No MCP server named 'bark' found.";
    for (server, stands) in [
        (format!("echo \"{sentence}\" >&2; exit 1"), "missing"),
        // A warning may come before it.
        (
            format!("echo 'WARNING: no aliases' >&2; echo \"{sentence}\" >&2; exit 1"),
            "missing",
        ),
        (format!("echo \"{sentence}\" >&2"), "not understood"),
        (format!("echo \"{sentence}\"; exit 1"), "Codex fails"),
        (
            format!("echo \"{sentence}\" >&2; echo 'and more' >&2; exit 1"),
            "Codex fails",
        ),
        (
            "echo 'Error: failed to load bootstrap configuration' >&2; exit 1".into(),
            "Codex fails",
        ),
        ("exit 1".into(), "Codex fails"),
    ] {
        user.codex("echo 'codex-cli 0.180.0'", &server);
        assert_eq!(
            user.state(),
            format!("agent: 0.180.0\nServer: {stands}\nWaking: off\n"),
            "{server}"
        );
    }
}

#[test]
fn a_codex_that_says_no_version_or_hangs_holds_up_nothing() {
    let user = User::new();
    for (version, agent) in [
        ("echo zebra", "says nothing"),
        ("echo 'codex-cli v0.180.0'", "says nothing"),
        ("true", "says nothing"),
        ("echo 'codex-cli 0.180.0'; exit 1", "0.180.0"),
        ("echo 'codex-cli 0.181.0-alpha.3'", "0.181.0-alpha.3"),
        // Only its own line, whole. A number somewhere may be anything, such as the address of a machine.
        ("echo 0.180.0", "says nothing"),
        ("echo 'zebra 0.180.0'", "says nothing"),
        ("echo 'codex-cli 0.180.0 zebra'", "says nothing"),
        ("echo ' codex-cli 0.180.0'", "says nothing"),
        ("echo 'codex-cli 192.0.2.77'", "says nothing"),
        ("echo 'codex-cli 1.2-192.0.2.77'", "says nothing"),
        (
            "echo 'proxy 192.0.2.77'; echo 'codex-cli 0.180.0'",
            "0.180.0",
        ),
        ("echo 192.0.2.77; echo 'codex-cli 0.180.0'", "0.180.0"),
        // Of 16384 bytes that are read, these are the last: the line went on, and is not taken for a whole one.
        (
            "head -c 16366 /dev/zero | tr '\\0' x; echo; echo 'codex-cli 0.180.07'",
            "says nothing",
        ),
        (
            "head -c 16366 /dev/zero | tr '\\0' x; echo; printf 'codex-cli 0.180.0'",
            "0.180.0",
        ),
    ] {
        user.codex(version, MISSING);
        assert_eq!(
            user.state(),
            format!("agent: {agent}\nServer: missing\nWaking: off\n")
        );
    }
    // One that does not answer is not asked a second time.
    fs::remove_file(user.path("calls")).unwrap();
    user.codex("exec sleep 60", MISSING);
    assert_eq!(user.state(), "agent: does not answer\n");
    assert_eq!(user.calls(), "/: --version\n");
    user.codex("echo 'codex-cli 0.180.0'", "exec sleep 60");
    assert_eq!(
        user.state(),
        "agent: 0.180.0\nServer: Codex fails\nWaking: off\n"
    );
}

/// bark waits 10 seconds for all of `state`, and the page for extensions gives an extension 9 of them. Codex is
/// asked twice. The longest way is a version that comes late and a second question that gets no answer.
#[test]
fn a_codex_that_is_slow_twice_is_done_within_what_bark_allows() {
    let user = User::new();
    user.codex("sleep 2; echo 'codex-cli 0.180.0'", "exec sleep 60");
    let started = Instant::now();
    assert_eq!(
        user.state(),
        "agent: 0.180.0\nServer: Codex fails\nWaking: off\n"
    );
    let took = started.elapsed();
    assert!(took <= STATE_WITHIN, "{took:?}");
    // It waited for both.
    assert!(took >= Duration::from_secs(4), "{took:?}");
}

/// Somebody who asks by hand names no bark. Then it is the one next to this program.
#[test]
fn without_a_bark_named_it_takes_the_one_next_to_it() {
    let user = User::new();
    let program = user.path("bin/bark-codex");
    fs::copy(PROGRAM, &program).unwrap();
    write_program(&user.path("bin/bark"), "#!/bin/sh\n");
    let state = || {
        let mut alone = Command::new(&program);
        let named = user.command();
        let set = named
            .get_envs()
            .filter_map(|(name, value)| Some((name, value?)));
        alone.arg("state").envs(set).env_remove("CODEX_HOME");
        said(&mut alone)
    };
    user.serves(&user.bark(), true, "null");
    assert_eq!(
        state(),
        "agent: 0.180.0\nServer: starts this bark\nWaking: off\n"
    );
    user.serves("/etc/bark", true, "null");
    let other = "agent: 0.180.0\nServer: starts another bark than this one\nWaking: off\n";
    assert_eq!(state(), other);
}

#[test]
fn it_says_whether_bark_wakes_a_session() {
    let user = User::new();
    user.codex(VERSION, MISSING);
    let switch = user.path(".codex/bark.toml");
    for (text, stands) in [
        ("wake = true\n", "on"),
        ("wake = false\n", "off"),
        ("wake = \"zebra\"\n", "not understood"),
    ] {
        fs::write(&switch, text).unwrap();
        let expected = format!("agent: 0.180.0\nServer: missing\nWaking: {stands}\n");
        assert_eq!(user.state(), expected, "{text}");
    }
}

/// `codex` is started from the root, and the folders that it gets are the ones that somebody meant.
#[test]
fn folders_that_are_no_full_path_stay_the_same_ones() {
    let user = User::new();
    user.codex(
        "echo 'codex-cli 0.180.0'",
        "echo \"$HOME $CODEX_HOME\" > \"$HOME/got\"",
    );
    let name = user.root.path().file_name().unwrap();
    let mut command = user.command();
    command
        .current_dir(user.root.path().parent().unwrap())
        .env("HOME", name)
        .env("CODEX_HOME", PathBuf::from(name).join("own"));
    said(&mut command);
    let got = fs::read_to_string(user.path("got")).unwrap();
    let expected = format!(
        "{} {}\n",
        user.root.path().display(),
        user.path("own").display()
    );
    assert_eq!(got, expected);
}
