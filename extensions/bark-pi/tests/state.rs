//! `bark-pi state`, which bark asks for a bug report: the version of pi first, then how bark stands there, in
//! sentences of its own. With a `pi` and a home of its own.

use std::fs;
use std::os::unix::fs::symlink;
use std::path::PathBuf;
use std::process::Command;
use std::time::Instant;

use bark_client::STATE_WITHIN;
use bark_testkit::process::{copy_program, make_pipe, run, write_program};
use serde_json::json;
use tempfile::TempDir;

const PROGRAM: &str = env!("CARGO_BIN_EXE_bark-pi");
const SCRIPT: &str = include_str!("../src/bark.js");
const NONE: &str = "File: missing\nServer in the settings: none\nWaking: off\n";

struct User {
    root: TempDir,
}

impl User {
    /// With a pi of this version.
    fn new() -> Self {
        let place = std::env::temp_dir().canonicalize().unwrap();
        let user = Self {
            root: tempfile::tempdir_in(place).unwrap(),
        };
        fs::create_dir(user.path("bin")).unwrap();
        fs::create_dir_all(user.path(".pi/agent/extensions")).unwrap();
        user.pi("echo 1.11.0");
        user
    }

    fn path(&self, name: &str) -> PathBuf {
        self.root.path().join(name)
    }

    fn text(&self, name: &str) -> String {
        self.path(name).into_os_string().into_string().unwrap()
    }

    /// With a `pi` that does this, and notes where and with what it was started.
    fn pi(&self, does: &str) {
        let does = format!("#!/bin/sh\necho \"$PWD: $*\" >> \"$HOME/calls\"\n{does}\n");
        write_program(&self.path("bin/pi"), &does);
    }

    fn file(&self) -> PathBuf {
        self.path(".pi/agent/extensions/bark.js")
    }

    fn servers(&self) -> PathBuf {
        self.path(".pi/agent/mcp.json")
    }

    /// For the bark `bin/bark`. Nothing looks whether it is there.
    fn command(&self) -> Command {
        let mut command = Command::new(PROGRAM);
        command
            .args(["--bark", &self.text("bin/bark"), "state"])
            .env_clear()
            .env(
                "PATH",
                format!("{}:/usr/bin:/bin", self.path("bin").display()),
            )
            .env("HOME", self.root.path());
        command
    }

    #[track_caller]
    fn state(&self) -> String {
        said(&mut self.command())
    }
}

#[track_caller]
fn said(command: &mut Command) -> String {
    let ran = run(command);
    assert!(ran.status.success() && ran.stderr.is_empty(), "{ran:?}");
    String::from_utf8(ran.stdout).unwrap()
}

/// Every machine gets every extension, so this is the usual case. What a pi left behind says nothing.
#[test]
fn without_pi_it_says_so_and_nothing_else() {
    let user = User::new();
    fs::remove_file(user.path("bin/pi")).unwrap();
    fs::write(user.servers(), "zebra").unwrap();
    assert_eq!(user.state(), "agent: not found\n");
}

#[test]
fn it_says_the_version_of_pi_only_if_that_is_one() {
    let user = User::new();
    assert_eq!(user.state(), format!("agent: 1.11.0\n{NONE}"));
    // Asked from the root, once, and nothing else.
    let calls = fs::read_to_string(user.path("calls")).unwrap();
    assert_eq!(calls, "/: --version\n");
    for (does, agent) in [
        ("echo 'zebra 9'; echo 1.12.0-beta.1", "1.12.0-beta.1"),
        ("echo 'pi 1.11.0'", "says nothing"),
        ("echo zebra; exit 1", "says nothing"),
        ("echo 1.11.0 >&2", "says nothing"),
        ("", "says nothing"),
    ] {
        user.pi(does);
        assert_eq!(user.state(), format!("agent: {agent}\n{NONE}"), "{does}");
    }
    write_program(&user.path("bin/pi"), "#!/nowhere/none\n");
    assert_eq!(user.state(), format!("agent: does not start\n{NONE}"));
}

#[test]
fn it_does_not_wait_longer_than_bark_does() {
    let user = User::new();
    user.pi("exec sleep 60");
    let begun = Instant::now();
    assert_eq!(user.state(), format!("agent: does not answer\n{NONE}"));
    assert!(begun.elapsed() < STATE_WITHIN, "{:?}", begun.elapsed());
}

#[test]
fn it_says_how_the_file_of_bark_stands() {
    let user = User::new();
    let bark = user.text("bin/bark");
    write_program(&user.path("bin/bark"), "#!/bin/sh\n");
    symlink(&bark, user.path("bark")).unwrap();
    let script = |bark: &str| SCRIPT.replace("/the/path/of/bark", bark);
    for (text, stands) in [
        (script(&bark), "starts this bark"),
        (
            script(&user.text("bark")),
            "starts this bark, by another path",
        ),
        (
            script("/home/zebra/bark"),
            "starts another bark than this one",
        ),
        (script("/home/zebra/other"), "another file has the name"),
        ("zebra".into(), "another file has the name"),
        (String::new(), "another file has the name"),
    ] {
        fs::write(user.file(), text).unwrap();
        let expected =
            format!("agent: 1.11.0\nFile: {stands}\nServer in the settings: none\nWaking: off\n");
        assert_eq!(user.state(), expected);
    }
    fs::remove_file(user.file()).unwrap();
    make_pipe(&user.file());
    let expected = "agent: 1.11.0\nFile: another file has the name\nServer in the settings: none\nWaking: off\n";
    assert_eq!(user.state(), expected);
}

#[test]
fn it_says_what_the_settings_have_beside_the_file() {
    let user = User::new();
    let bark = user.text("bin/bark");
    write_program(&user.path("bin/bark"), "#!/bin/sh\n");
    symlink(&bark, user.path("bark")).unwrap();
    let server = |command: &str, on: bool| {
        let env = json!({"TOKEN": "zebra"});
        json!({"mcpServers": {"bark": {"command": command, "args": ["mcp"], "enabled": on, "env": env}}}).to_string()
    };
    for (text, stands) in [
        ("{}".into(), "none"),
        (server(&bark, true), "starts this bark"),
        (server(&bark, false), "starts this bark, turned off"),
        (
            server(&user.text("bark"), true),
            "starts this bark, by another path",
        ),
        (
            server(&user.text("bark"), false),
            "starts this bark, by another path, turned off",
        ),
        (
            server("/home/zebra/bark", true),
            "starts another bark than this one",
        ),
        (
            server("/home/zebra/other", true),
            "another server has the name",
        ),
        ("zebra".into(), "not understood"),
        (r#"{"mcpServers": 7}"#.into(), "not understood"),
        (
            " ".repeat(4 * 1024 * 1024 + 1),
            "not looked at, the file is too long",
        ),
    ] {
        fs::write(user.servers(), text).unwrap();
        let expected = format!(
            "agent: 1.11.0\nFile: missing\nServer in the settings: {stands}\nWaking: off\n"
        );
        assert_eq!(user.state(), expected);
    }
    fs::remove_file(user.servers()).unwrap();
    make_pipe(&user.servers());
    let expected =
        "agent: 1.11.0\nFile: missing\nServer in the settings: not understood\nWaking: off\n";
    assert_eq!(user.state(), expected);
}

/// As `setup` sees it, in words of its own: what is in those files is not for a report.
#[test]
fn it_says_when_pi_does_not_load_the_file() {
    let user = User::new();
    let bark = user.text("bin/bark");
    write_program(&user.path("bin/bark"), "#!/bin/sh\n");
    let script = SCRIPT.replace("/the/path/of/bark", &bark);
    let off = r#"{"extensions": ["-extensions/bark.js"]}"#;
    for (file, text, how) in [
        ("settings.json", off, ", turned off in the settings"),
        (
            "settings.json",
            "zebra",
            ", and the settings may turn it off",
        ),
        (
            "extensions/index.ts",
            "",
            ", and pi takes another file in its place",
        ),
        (
            "extensions/package.json",
            "zebra",
            ", and pi may take another file in its place",
        ),
        (
            "extensions/.gitignore",
            "zebra*\n*\n",
            ", and another file there turns it off",
        ),
        (
            "extensions/.gitignore",
            "[z]ebra",
            ", and another file there may turn it off",
        ),
        ("extensions/.gitignore", "zebra", ""),
    ] {
        let path = user.path(".pi/agent").join(file);
        fs::write(&path, text).unwrap();
        for (has_file, stands) in [(true, "starts this bark"), (false, "missing")] {
            match has_file {
                true => fs::write(user.file(), &script).unwrap(),
                false => fs::remove_file(user.file()).unwrap(),
            }
            let expected = format!(
                "agent: 1.11.0\nFile: {stands}{how}\nServer in the settings: none\nWaking: off\n"
            );
            assert_eq!(user.state(), expected, "{file}");
        }
        fs::remove_file(path).unwrap();
    }
}

#[test]
fn it_looks_where_pi_keeps_its_files() {
    let user = User::new();
    fs::create_dir(user.path("other")).unwrap();
    fs::write(user.path("other/mcp.json"), "zebra").unwrap();
    let state = |place: &str| said(user.command().env("PI_CODING_AGENT_DIR", place));
    let other =
        "agent: 1.11.0\nFile: missing\nServer in the settings: not understood\nWaking: off\n";
    assert_eq!(state(&user.text("other")), other);
    assert_eq!(state("~/other"), other);
    let lost = "agent: 1.11.0\nSettings: not found\n";
    assert_eq!(state("other"), lost);
    assert_eq!(said(user.command().env("HOME", "nowhere")), lost);
}

/// Started by hand, it asks for the bark beside it.
#[test]
fn without_a_name_for_bark_it_takes_the_one_beside_it() {
    let user = User::new();
    let own = user.path("bin/bark-pi");
    copy_program(PROGRAM.as_ref(), &own);
    write_program(&user.path("bin/bark"), "#!/bin/sh\n");
    let script = SCRIPT.replace("/the/path/of/bark", &user.text("bin/bark"));
    fs::write(user.file(), script).unwrap();
    let mut command = Command::new(own);
    command
        .arg("state")
        .env_clear()
        .env("HOME", user.root.path());
    command.env("PATH", user.path("bin"));
    let expected =
        "agent: 1.11.0\nFile: starts this bark\nServer in the settings: none\nWaking: off\n";
    assert_eq!(said(&mut command), expected);
}

#[test]
fn it_says_whether_bark_wakes_a_window() {
    let user = User::new();
    let switch = user.path(".pi/agent/bark.toml");
    for (text, stands) in [
        ("wake = true\n", "on"),
        ("wake = false\n", "off"),
        ("", "not understood"),
        ("wake = true\nzebra = 1\n", "not understood"),
        ("zebra", "not understood"),
    ] {
        fs::write(&switch, text).unwrap();
        let state = user.state();
        assert!(state.ends_with(&format!("\nWaking: {stands}\n")), "{state}");
        assert!(!state.contains("zebra"), "{state}");
    }
}
