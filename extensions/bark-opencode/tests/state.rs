//! `bark-opencode state`, which bark asks for a bug report: the version of OpenCode first, then how bark stands there, in
//! sentences of its own. With an `opencode` and a home of its own.

use std::fs;
use std::os::unix::fs::symlink;
use std::path::PathBuf;
use std::process::Command;
use std::time::Instant;

use bark_client::STATE_WITHIN;
use bark_testkit::process::{copy_program, make_pipe, run, write_program};
use tempfile::TempDir;

const PROGRAM: &str = env!("CARGO_BIN_EXE_bark-opencode");
const SERVER: &str = include_str!("../src/server.js");
const WINDOW: &str = include_str!("../src/tui.js");

struct User {
    root: TempDir,
}

impl User {
    /// With an OpenCode of this version.
    fn new() -> Self {
        let place = std::env::temp_dir().canonicalize().unwrap();
        let user = Self {
            root: tempfile::tempdir_in(place).unwrap(),
        };
        fs::create_dir(user.path("bin")).unwrap();
        fs::create_dir_all(user.path(".config/opencode/plugins/bark")).unwrap();
        user.opencode("echo opencode v2.6.7");
        user
    }

    fn path(&self, name: &str) -> PathBuf {
        self.root.path().join(name)
    }

    fn text(&self, name: &str) -> String {
        self.path(name).into_os_string().into_string().unwrap()
    }

    /// With an `opencode` that does this, and notes where and with what it was started.
    fn opencode(&self, does: &str) {
        let does = format!("#!/bin/sh\necho \"$PWD: $*\" >> \"$HOME/calls\"\n{does}\n");
        write_program(&self.path("bin/opencode"), &does);
    }

    /// A file in OpenCode's folder.
    fn write(&self, name: &str, text: &str) {
        fs::write(self.path(".config/opencode").join(name), text).unwrap();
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

    /// How the parts stand, after the version.
    #[track_caller]
    fn stands(&self, service: &str, windows: &str, servers: &[&str], waking: &str) {
        let servers: String = servers
            .iter()
            .map(|it| format!("Server in the settings: {it}\n"))
            .collect();
        let expected = format!(
            "agent: 2.6.7\nFile for the service: {service}\nFile for the windows: {windows}\n{servers}Waking: {waking}\n"
        );
        assert_eq!(self.state(), expected);
    }
}

#[track_caller]
fn said(command: &mut Command) -> String {
    let ran = run(command);
    assert!(ran.status.success() && ran.stderr.is_empty(), "{ran:?}");
    String::from_utf8(ran.stdout).unwrap()
}

fn server(bark: &str) -> String {
    SERVER.replace("/the/path/of/bark", bark)
}

#[test]
fn without_opencode_it_says_so_and_nothing_else() {
    let user = User::new();
    fs::remove_file(user.path("bin/opencode")).unwrap();
    user.write("plugins/bark/server.js", &server(&user.text("bin/bark")));
    assert_eq!(user.state(), "agent: not found\n");
}

/// It is asked from a folder that is no project.
#[test]
fn it_says_the_version_of_opencode_only_if_that_is_one() {
    let user = User::new();
    for (does, agent) in [
        ("echo opencode v2.6.7", "2.6.7"),
        ("echo a word before; echo 1.18.4", "1.18.4"),
        ("echo zebra 2.6.7", "says nothing"),
        ("echo opencode vzebra", "says nothing"),
        ("exit 1", "says nothing"),
    ] {
        user.opencode(does);
        let state = user.state();
        let first = state.lines().next().unwrap();
        assert_eq!(first, format!("agent: {agent}"), "{does}");
    }
    let calls = fs::read_to_string(user.path("calls")).unwrap();
    assert!(calls.lines().all(|call| call == "/: --version"), "{calls}");
}

#[test]
fn it_does_not_wait_longer_than_bark_does() {
    let user = User::new();
    user.opencode("exec sleep 60");
    let started = Instant::now();
    let state = user.state();
    assert!(state.starts_with("agent: does not answer\n"), "{state}");
    assert!(started.elapsed() < STATE_WITHIN);
}

#[test]
fn it_says_how_the_two_files_stand() {
    let user = User::new();
    user.stands("missing", "missing", &["none"], "off");
    let bark = user.text("bin/bark");
    let link = user.text("bark");
    write_program(&user.path("bin/bark"), "#!/bin/sh\n");
    symlink(&bark, &link).unwrap();
    for (service, stands) in [
        (server(&bark), "starts this bark"),
        (server(&link), "starts this bark, by another path"),
        (
            server("/home/zebra/bark"),
            "starts another bark than this one",
        ),
        ("zebra".into(), "another file has the name"),
    ] {
        user.write("plugins/bark/server.js", &service);
        user.stands(stands, "missing", &["none"], "off");
    }
    user.write("plugins/bark/tui.js", WINDOW);
    user.stands("another file has the name", "is there", &["none"], "off");
    let tui = user.path(".config/opencode/plugins/bark/tui.js");
    fs::remove_file(&tui).unwrap();
    make_pipe(&tui);
    user.stands(
        "another file has the name",
        "another file has the name",
        &["none"],
        "off",
    );
}

#[test]
fn it_says_which_servers_the_settings_have() {
    let user = User::new();
    let entry = |command: &str, more: &str| {
        format!(
            "{{\"command\": [\"{command}\", \"mcp\"]{more}, \"environment\": {{\"A\": \"zebra\"}}}}"
        )
    };
    let this = user.text("bin/bark");
    let new = |entry: &str| format!("{{\"mcp\": {{\"servers\": {{\"bark\": {entry}}}}}}}");
    let old = |entry: &str| format!("{{\"mcp\": {{\"bark\": {entry}}}}}");
    for (text, stands) in [
        (new(&entry(&this, "")), "starts this bark"),
        (
            new(&entry(&this, ", \"disabled\": true")),
            "starts this bark, turned off",
        ),
        (
            old(&entry("/home/zebra/bark", ", \"enabled\": false")),
            "starts another bark than this one, turned off",
        ),
        (
            new(&entry("/home/zebra/other", "")),
            "another server has the name",
        ),
        ("zebra".into(), "not understood"),
        (
            " ".repeat(4 * 1024 * 1024 + 1),
            "not looked at, the file is too long",
        ),
    ] {
        user.write("opencode.json", &text);
        let plugin = match stands {
            "not understood" | "not looked at, the file is too long" => {
                "missing, and the settings may turn it off"
            }
            _ => "missing",
        };
        user.stands(plugin, "missing", &[stands], "off");
    }
    // One in each file.
    user.write("opencode.json", &new(&entry(&this, "")));
    user.write("opencode.jsonc", &format!("// zebra\n{}", old("7")));
    user.stands(
        "missing",
        "missing",
        &["starts this bark", "another server has the name"],
        "off",
    );
}

#[test]
fn it_says_when_the_settings_turn_a_file_off() {
    let user = User::new();
    user.write("plugins/bark/tui.js", WINDOW);
    user.write("opencode.json", "{\"plugins\": [\"-bark*\"]}");
    user.stands(
        "missing, turned off in the settings",
        "is there",
        &["none"],
        "off",
    );
    user.write("opencode.jsonc", "{\"plugins\": [\"bark\"]}");
    user.stands("missing", "is there", &["none"], "off");
    user.write("cli.json", "{\"plugins\": [\"-bark*\"]}");
    user.stands(
        "missing",
        "is there, turned off in the settings",
        &["none"],
        "off",
    );
    user.write("cli.json", "zebra");
    user.stands(
        "missing",
        "is there, and the settings may turn it off",
        &["none"],
        "off",
    );
}

#[test]
fn it_says_whether_bark_wakes_a_session() {
    let user = User::new();
    for (text, stands) in [
        ("wake = true\n", "on"),
        ("wake = false\n", "off"),
        ("zebra", "not understood"),
    ] {
        user.write("bark.toml", text);
        user.stands("missing", "missing", &["none"], stands);
    }
}

#[test]
fn it_looks_where_opencode_keeps_its_files() {
    let user = User::new();
    fs::create_dir_all(user.path("own")).unwrap();
    fs::write(user.path("own/bark.toml"), "wake = true\n").unwrap();
    let mut command = user.command();
    let state = said(command.env("OPENCODE_CONFIG_DIR", user.path("own")));
    assert!(state.ends_with("\nWaking: on\n"), "{state}");
    let state = said(user.command().env_remove("HOME"));
    assert_eq!(state, "agent: 2.6.7\nSettings: not found\n");
}

#[test]
fn without_a_name_for_bark_it_takes_the_one_beside_it() {
    let user = User::new();
    copy_program(PROGRAM.as_ref(), &user.path("bin/bark-opencode"));
    write_program(&user.path("bin/bark"), "#!/bin/sh\n");
    user.write("plugins/bark/server.js", &server(&user.text("bin/bark")));
    let mut command = Command::new(user.path("bin/bark-opencode"));
    command.arg("state").env_clear();
    command.env("PATH", format!("{}:/usr/bin:/bin", user.text("bin")));
    let state = said(command.env("HOME", user.root.path()));
    assert!(
        state.contains("\nFile for the service: starts this bark\n"),
        "{state}"
    );
}
