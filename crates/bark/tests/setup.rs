//! `bark setup`, against a folder and a `claude` of its own. Never against the real ones.

mod place;

use std::fs::{self, Permissions};
use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use bark_testkit::process::{copy_program, run, write_program};
use place::{BARK, Place};
use serde_json::{Value, json};
use tempfile::TempDir;

/// Does to `.claude.json` what the real one does, and notes how it was called.
const CLAUDE: &str = r#"#!/bin/sh
[ -n "$CLAUDE_CONFIG_DIR" ] || CLAUDE_CONFIG_DIR=$HOME
echo "$*" >> "$CLAUDE_CONFIG_DIR/calls"
case "$2" in
    add) echo "{\"mcpServers\":{\"bark\":{\"type\":\"stdio\",\"command\":\"$7\",\"args\":[\"$8\"],\"env\":{}}}}" ;;
    remove) echo '{"mcpServers":{}}' ;;
esac > "$CLAUDE_CONFIG_DIR/.claude.json"
"#;

/// Not in alphabetical order, with hooks of others and a number that must stay as it is.
const SETTINGS: &str = r#"{
  "$schema": "https://json.schemastore.org/claude-code-settings.json",
  "model": "opus",
  "env": {
    "Z": "ü",
    "A": "1"
  },
  "hooks": {
    "Stop": [
      {
        "matcher": "",
        "hooks": [
          {
            "type": "command",
            "command": "notify hook wait",
            "async": true
          }
        ]
      }
    ],
    "PreToolUse": []
  },
  "ratio": 1.0,
  "cleanupPeriodDays": 9999
}
"#;

struct Home {
    place: Place,
    root: TempDir,
}

impl Home {
    fn new() -> Self {
        place::extension("claude");
        let home = Self {
            place: Place::new(),
            root: tempfile::tempdir().unwrap(),
        };
        fs::create_dir(home.path("bin")).unwrap();
        write_program(&home.path("bin/claude"), CLAUDE);
        fs::create_dir(home.path("claude")).unwrap();
        home
    }

    fn with(settings: &str) -> Self {
        let home = Self::new();
        fs::write(home.settings(), settings).unwrap();
        home
    }

    fn path(&self, name: &str) -> PathBuf {
        self.root.path().join(name)
    }

    fn settings(&self) -> PathBuf {
        self.path("claude/settings.json")
    }

    fn copy(&self) -> PathBuf {
        self.path("claude/settings.json.before-bark")
    }

    fn read(&self) -> String {
        fs::read_to_string(self.settings()).unwrap()
    }

    /// How `claude` was called.
    fn calls(&self) -> String {
        fs::read_to_string(self.path("claude/calls")).unwrap_or_default()
    }

    fn command(&self, program: &Path, args: &[&str]) -> Command {
        let path = format!("{}:/usr/bin:/bin", self.path("bin").display());
        let mut command = Command::new(program);
        command
            .arg("setup")
            .args(args)
            .env("PATH", path)
            .env("HOME", self.root.path())
            .env("CLAUDE_CONFIG_DIR", self.path("claude"))
            .envs(self.place.environment())
            .stdin(Stdio::null());
        command
    }

    fn works(&self, args: &[&str]) -> String {
        said(run(&mut self.command(Path::new(BARK), args)))
    }

    /// What it says about why it did not work.
    fn fails(&self, args: &[&str]) -> String {
        let ran = run(&mut self.command(Path::new(BARK), args));
        assert_eq!(ran.status.code(), Some(1), "{ran:?}");
        String::from_utf8(ran.stderr).unwrap()
    }
}

fn said(ran: Output) -> String {
    assert!(ran.status.success(), "{ran:?}");
    String::from_utf8(ran.stdout).unwrap()
}

/// The hooks that were tried with real sessions.
fn hooks(program: &str) -> [(&'static str, Value); 3] {
    let wait = json!({
        "type": "command",
        "command": format!("{program} hook wait"),
        "asyncRewake": true,
        "rewakeMessage": "Nothing failed. This is news from bark:",
        "rewakeSummary": "bark: news",
        "timeout": 604_800,
    });
    let unread = json!({"type": "command", "command": format!("{program} hook unread")});
    [
        ("SessionStart", json!({"hooks": [wait]})),
        ("Stop", json!({"hooks": [wait]})),
        ("UserPromptSubmit", json!({"hooks": [unread, wait]})),
    ]
}

#[test]
fn it_shows_what_it_would_add_and_changes_nothing() {
    let home = Home::with(SETTINGS);
    let shown = home.works(&[]);
    let add = format!("claude mcp add --scope user bark -- {BARK} mcp");
    for part in [
        &add,
        &home.settings().display().to_string(),
        &format!("{BARK} hook wait"),
        &format!("{BARK} hook unread"),
        "SessionStart",
        "bark setup --write",
    ] {
        assert!(shown.contains(part), "{part}: {shown}");
    }
    assert_eq!(home.read(), SETTINGS);
    assert_eq!(fs::read_dir(home.path("claude")).unwrap().count(), 1);
    assert!(home.place.nodes().is_empty());
}

#[test]
fn it_adds_only_its_own_and_takes_only_that_out_again() {
    let home = Home::with(SETTINGS);
    fs::set_permissions(home.settings(), Permissions::from_mode(0o640)).unwrap();
    let done = home.works(&["--write"]);
    assert!(done.contains("can be woken"), "{done}");
    let add = format!("mcp add --scope user bark -- {BARK} mcp\n");
    assert_eq!(home.calls(), add);

    let mut expected: Value = serde_json::from_str(SETTINGS).unwrap();
    for (event, group) in hooks(BARK) {
        let groups = &mut expected["hooks"][event];
        match groups.as_array_mut() {
            Some(groups) => groups.push(group),
            None => *groups = json!([group]),
        }
    }
    let written: Value = serde_json::from_str(&home.read()).unwrap();
    assert_eq!(written, expected);
    assert_eq!(fs::read_to_string(home.copy()).unwrap(), SETTINGS);
    for file in [home.settings(), home.copy()] {
        assert_eq!(fs::metadata(&file).unwrap().mode() & 0o777, 0o640);
    }

    home.works(&["--remove"]);
    assert_eq!(home.read(), SETTINGS, "in the same order");
    assert_eq!(home.calls(), format!("{add}mcp remove --scope user bark\n"));
    let left = home.works(&["--remove"]);
    assert!(left.contains("is not in Claude Code"), "{left}");
    assert_eq!(home.calls().lines().count(), 2);
}

#[test]
fn the_second_time_changes_nothing() {
    let home = Home::with(SETTINGS);
    home.works(&["--write"]);
    let before = (home.read(), fs::metadata(home.settings()).unwrap().ino());
    fs::remove_file(home.copy()).unwrap();
    for args in [&["--write"][..], &[]] {
        let again = home.works(args);
        assert!(again.contains("already"), "{again}");
    }
    let after = (home.read(), fs::metadata(home.settings()).unwrap().ino());
    assert_eq!(after, before);
    assert!(!home.copy().exists());
    assert_eq!(home.calls().lines().count(), 1);
}

/// It was stopped halfway, or somebody took one part out by hand.
#[test]
fn half_of_it_is_completed_or_taken_out() {
    let settings_only = |home: &Home| fs::remove_file(home.path("claude/.claude.json")).unwrap();
    let server_only = |home: &Home| fs::write(home.settings(), SETTINGS).unwrap();
    for halve in [&settings_only as &dyn Fn(&Home), &server_only] {
        let home = Home::with(SETTINGS);
        home.works(&["--write"]);
        let whole = home.read();
        halve(&home);
        let shown = home.works(&[]);
        assert!(shown.contains("bark setup --write"), "{shown}");
        home.works(&["--write"]);
        assert_eq!(home.read(), whole);
        halve(&home);
        home.works(&["--remove"]);
        assert_eq!(home.read(), SETTINGS);
        let left = home.works(&["--remove"]);
        assert!(left.contains("is not in Claude Code"), "{left}");
    }
}

#[test]
fn what_it_cannot_read_is_left_alone() {
    for broken in [
        "",
        "{\"model\": ",
        "[]",
        r#"{"hooks": []}"#,
        r#"{"hooks": {"Stop": {}}}"#,
        r#"{"hooks": {"Stop": ["bark hook wait"]}}"#,
        r#"{"hooks": {"Stop": [{"hooks": "bark hook wait"}]}}"#,
    ] {
        let home = Home::with(broken);
        for args in [&["--write"][..], &["--remove"], &[]] {
            let why = home.fails(args);
            assert!(why.contains("settings.json"), "{broken}: {why}");
        }
        assert_eq!(home.read(), broken);
        assert_eq!(home.calls(), "", "{broken}");
    }
    let home = Home::new();
    fs::create_dir(home.settings()).unwrap();
    let why = home.fails(&["--write"]);
    assert!(why.contains("settings.json"), "{why}");
    assert_eq!(home.calls(), "", "it is there, but is no file");

    let home = Home::with(SETTINGS);
    fs::write(home.path("claude/.claude.json"), "{").unwrap();
    let why = home.fails(&["--write"]);
    assert!(why.contains(".claude.json"), "{why}");
    assert_eq!(
        (home.read(), home.calls()),
        (SETTINGS.into(), String::new())
    );
}

/// It was installed somewhere else before. Two waiting hooks would take turns replacing each other.
#[test]
fn another_path_replaces_the_old_one() {
    let wait =
        |program: &str| json!({"type": "command", "command": format!("{program} hook wait")});
    let old = json!({"hooks": {"Stop": [
        {"hooks": [wait("/old/bark"), wait("notify"), wait("'/some dir/bark'")]},
        {"hooks": [wait("bark")]},
    ]}});
    let home = Home::with(&old.to_string());
    let server = json!({"mcpServers": {"bark": {"command": "/old/bark", "args": ["mcp"]}}});
    fs::write(home.path("claude/.claude.json"), server.to_string()).unwrap();
    home.works(&["--write"]);
    let written: Value = serde_json::from_str(&home.read()).unwrap();
    let [start, stop, prompt] = hooks(BARK).map(|(_, group)| group);
    let expected = json!({"hooks": {
        "Stop": [{"hooks": [wait("notify")]}, stop],
        "SessionStart": [start],
        "UserPromptSubmit": [prompt],
    }});
    assert_eq!(written, expected);
    assert!(!home.copy().exists(), "bark was in it before");
    let calls = home.calls();
    let calls: Vec<_> = calls.lines().collect();
    assert_eq!(calls[0], "mcp remove --scope user bark");
    assert!(calls[1].starts_with("mcp add "), "{calls:?}");
}

#[test]
fn a_server_of_somebody_else_with_its_name_is_left_alone() {
    for theirs in [
        json!({"type": "http", "url": "https://bark.example"}),
        json!({"command": "/usr/bin/bark", "args": ["--loud"]}),
        json!({"command": "/usr/bin/dog", "args": ["mcp"]}),
    ] {
        let home = Home::with(SETTINGS);
        let server = json!({"mcpServers": {"bark": theirs}});
        fs::write(home.path("claude/.claude.json"), server.to_string()).unwrap();
        for args in [&["--write"][..], &["--remove"]] {
            let why = home.fails(args);
            assert!(why.contains("another server"), "{why}");
        }
        assert_eq!(
            (home.read(), home.calls()),
            (SETTINGS.into(), String::new())
        );
    }
}

#[test]
fn without_claude_nothing_changes() {
    let home = Home::with(SETTINGS);
    fs::remove_file(home.path("bin/claude")).unwrap();
    let why = home.fails(&["--write"]);
    assert!(why.contains("`claude`"), "{why}");
    let broken = "#!/bin/sh\necho broken >&2\nexit 1\n";
    write_program(&home.path("bin/claude"), broken);
    let why = home.fails(&["--write"]);
    assert!(why.contains("broken"), "{why}");
    assert_eq!(home.read(), SETTINGS);
}

/// Many keep their settings in a repository, behind a link.
#[test]
fn a_link_stays_a_link() {
    let home = Home::new();
    let real = home.path("dotfiles.json");
    fs::write(&real, SETTINGS).unwrap();
    symlink(&real, home.settings()).unwrap();
    home.works(&["--write"]);
    assert!(home.settings().is_symlink());
    assert!(fs::read_to_string(real).unwrap().contains("hook unread"));
}

#[test]
fn without_settings_it_makes_a_private_file_in_the_home_folder() {
    let home = Home::new();
    let mut command = home.command(Path::new(BARK), &["--write"]);
    said(run(command.env("CLAUDE_CONFIG_DIR", "")));
    let settings = home.path(".claude/settings.json");
    assert_eq!(fs::metadata(&settings).unwrap().mode() & 0o777, 0o600);
    let written: Value = serde_json::from_str(&fs::read_to_string(settings).unwrap()).unwrap();
    assert_eq!(written["hooks"].as_object().unwrap().len(), 3);
    assert!(home.path(".claude.json").exists());
}

/// Claude Code gives the command to a shell.
#[test]
fn a_path_with_a_space_or_a_quote_works() {
    let home = Home::new();
    let folder = home.path("it's a dir");
    fs::create_dir(&folder).unwrap();
    let program = folder.join("bark");
    place::copy(&program, &["claude"]);
    said(run(&mut home.command(&program, &["--write"])));
    let written: Value = serde_json::from_str(&home.read()).unwrap();
    let hook = &written["hooks"]["UserPromptSubmit"][0]["hooks"][0]["command"];
    let mut shell = Command::new("sh");
    shell
        .args(["-c", hook.as_str().unwrap()])
        .env_remove("CLAUDE_PID");
    let ran = run(&mut shell);
    let why = String::from_utf8(ran.stderr).unwrap();
    assert!(why.contains("CLAUDE_PID is not set"), "{why}");
    let again = said(run(&mut home.command(&program, &["--write"])));
    assert!(again.contains("already"), "it knows its own: {again}");
}

#[test]
fn it_says_when_no_session_can_be_woken() {
    let home = Home::with(r#"{"disableAllHooks": true}"#);
    let why = home.fails(&["--write"]);
    assert!(why.contains("disableAllHooks"), "{why}");

    let home = Home::new();
    fs::write(&home.place.folders.data, "in the way").unwrap();
    let why = home.fails(&["--write"]);
    assert!(why.contains("the node"), "{why}");
}

/// Only a hook that runs nothing but bark is taken for its own.
#[test]
fn a_longer_command_of_the_user_stays_and_is_named() {
    for theirs in [
        "echo done >> /tmp/log; /home/u/.cargo/bin/bark hook wait",
        "BARK_DATA_DIR=/x /home/u/.cargo/bin/bark hook unread",
        "bark hook unread || true",
        "\"$HOME/.cargo/bin/bark\" hook wait",
    ] {
        let settings = json!({"hooks": {"Stop": [{"hooks": [
            {"type": "command", "command": theirs},
        ]}]}});
        let home = Home::with(&settings.to_string());
        for args in [&["--write"][..], &["--remove"], &["--remove"]] {
            let done = home.works(args);
            assert!(done.contains(theirs), "{args:?}: {done}");
        }
        let left: Value = serde_json::from_str(&home.read()).unwrap();
        assert_eq!(left, settings);
    }
}

/// It would not know its own hooks and server again.
#[test]
fn a_program_with_another_name_is_refused() {
    let home = Home::with(SETTINGS);
    let program = home.path("bark-0.2.0");
    place::copy(&program, &["claude"]);
    let link = home.path("bark");
    symlink(&program, &link).unwrap();
    // Only on Linux a program that is started through a link has the name of the file behind it.
    let started = if cfg!(target_os = "linux") {
        &link
    } else {
        &program
    };
    let ran = run(&mut home.command(started, &["--write"]));
    assert_eq!(ran.status.code(), Some(1));
    let why = String::from_utf8(ran.stderr).unwrap();
    assert!(why.contains("bark-0.2.0"), "{why}");
    assert_eq!(
        (home.read(), home.calls()),
        (SETTINGS.into(), String::new())
    );
}

#[test]
fn the_first_copy_is_kept() {
    let home = Home::with(SETTINGS);
    fs::set_permissions(home.settings(), Permissions::from_mode(0o444)).unwrap();
    home.works(&["--write"]);
    home.works(&["--remove"]);
    let later = SETTINGS.replace("opus", "haiku");
    fs::remove_file(home.settings()).unwrap();
    fs::write(home.settings(), later).unwrap();
    home.works(&["--write"]);
    assert_eq!(fs::read_to_string(home.copy()).unwrap(), SETTINGS);
}

#[test]
fn an_old_server_with_variables_is_not_replaced() {
    let home = Home::with(SETTINGS);
    let server = |command: &str| {
        let env = json!({"BARK_DATA_DIR": "/x"});
        let server = json!({"command": command, "args": ["mcp"], "env": env});
        json!({"mcpServers": {"bark": server}}).to_string()
    };
    fs::write(home.path("claude/.claude.json"), server("/old/bark")).unwrap();
    let why = home.fails(&["--write"]);
    assert!(why.contains("env"), "{why}");
    assert_eq!(
        (home.read(), home.calls()),
        (SETTINGS.into(), String::new())
    );
    home.works(&["--remove"]);

    fs::write(home.path("claude/.claude.json"), server(BARK)).unwrap();
    home.works(&["--write"]);
    assert_eq!(home.calls().lines().count(), 1, "only the removal before");
}

/// The folder with the real file may not be mounted.
#[test]
fn a_link_to_nothing_is_left_alone() {
    let home = Home::new();
    symlink(home.path("gone/settings.json"), home.settings()).unwrap();
    let why = home.fails(&["--write"]);
    assert!(why.contains("settings.json"), "{why}");
    assert!(home.settings().is_symlink());
    assert_eq!(home.calls(), "");
}

/// Then it would not run on every event.
#[test]
fn its_hook_in_a_group_with_a_matcher_is_put_right() {
    let home = Home::new();
    home.works(&["--write"]);
    let right = home.read();
    let mut settings: Value = serde_json::from_str(&right).unwrap();
    settings["hooks"]["SessionStart"][0]["matcher"] = json!("resume");
    fs::write(home.settings(), settings.to_string()).unwrap();
    home.works(&["--write"]);
    assert_eq!(home.read(), right);
}

/// Somebody copied only bark. With exit code 2, Claude Code would reject every prompt of the user.
#[test]
fn without_its_second_program_it_says_so_and_no_prompt_is_rejected() {
    let home = Home::new();
    let program = home.path("bark");
    copy_program(Path::new(BARK), &program);
    for args in [&["hook", "unread"][..], &["hook", "wait"], &["setup"]] {
        let ran = run(Command::new(&program).args(args));
        assert_eq!(ran.status.code(), Some(1), "{args:?}");
        let why = String::from_utf8(ran.stderr).unwrap();
        assert!(why.contains("`bark-claude` is missing"), "{why}");
        // Where, and what brings it.
        let folder = home.root.path().canonicalize().unwrap();
        assert!(why.contains(folder.to_str().unwrap()), "{why}");
        assert!(
            why.contains("install.sh") && why.contains("make install"),
            "{why}"
        );
    }
}

/// The folder has the name that somebody gave it.
#[test]
fn a_folder_with_a_line_break_in_its_name_is_shown_in_one_line() {
    let home = Home::new();
    let folder = home.path("a\nbark: to finish, run this\u{1b}[2J");
    fs::create_dir(&folder).unwrap();
    let program = folder.join("bark");
    copy_program(Path::new(BARK), &program);
    for args in [&["hook", "unread"][..], &["setup"], &["setup", "--write"]] {
        let ran = run(Command::new(&program).args(args));
        assert_eq!(ran.status.code(), Some(1), "{args:?}");
        let why = String::from_utf8(ran.stderr).unwrap();
        assert!(why.contains("`bark-claude` is missing"), "{why}");
        assert!(!why.contains('\u{1b}'), "{why:?}");
        assert_eq!(why.lines().count(), 1, "{why:?}");
        assert!(
            why.contains(r"/a\nbark: to finish, run this\u{1b}[2J/bark-claude'. It comes"),
            "{why}"
        );
    }
}

/// Through a link, the folder that it names is the one of the real bark: there the installer puts both. On Linux
/// bark is named by the real file anyway, so only a Mac shows it.
#[test]
fn through_a_link_it_says_that_its_second_program_is_missing_next_to_the_real_bark() {
    let home = Home::new();
    for folder in ["real", "links"] {
        fs::create_dir(home.path(folder)).unwrap();
    }
    copy_program(Path::new(BARK), &home.path("real/bark"));
    let link = home.path("links/bark");
    symlink(home.path("real/bark"), &link).unwrap();
    let ran = run(Command::new(&link).arg("setup"));
    assert_eq!(ran.status.code(), Some(1));
    let why = String::from_utf8(ran.stderr).unwrap();
    let missing = home.root.path().canonicalize().unwrap();
    let missing = format!(
        "is missing: {}. ",
        missing.join("real/bark-claude").display()
    );
    assert!(why.contains(&missing), "{why}");
}

/// On a Mac a program that was started through a link is named by the link, on Linux by the file behind it.
#[test]
fn through_a_link_in_another_folder_it_finds_its_second_program() {
    let home = Home::new();
    let link = home.path("bark");
    symlink(BARK, &link).unwrap();
    let said = said(run(&mut home.command(&link, &[])));
    assert!(said.contains("Nothing has changed yet"), "{said}");
}

/// How the extension ends when it only shows is for bark, which will ask all of them. Whoever runs `bark setup`
/// gets 0 for each of the three that are no fault, as always.
#[test]
fn showing_ends_well_whatever_it_would_do() {
    let home = Home::with(SETTINGS);
    let ends = |args: &[&str]| {
        let ran = run(&mut home.command(Path::new(BARK), args));
        assert!(ran.stderr.is_empty(), "{ran:?}");
        (ran.status.code(), String::from_utf8(ran.stdout).unwrap())
    };
    let (code, plan) = ends(&[]);
    assert_eq!(code, Some(0), "{plan}");
    assert!(plan.contains("Nothing has changed yet"), "{plan}");

    home.works(&["--write"]);
    let same = (Some(0), "bark is already in Claude Code.\n".to_owned());
    assert_eq!(ends(&[]), same);

    fs::remove_file(home.path("bin/claude")).unwrap();
    let absent = "bark finds no Claude Code: `claude` is not on the PATH.\n";
    assert_eq!(ends(&[]), (Some(0), absent.to_owned()));

    // What it cannot do is a fault, as always.
    fs::write(home.settings(), "[").unwrap();
    write_program(&home.path("bin/claude"), CLAUDE);
    let why = home.fails(&[]);
    assert!(why.contains("is left alone"), "{why}");
}

/// What it wrote about why it failed. On a busy computer bark first says that it waits for its other program.
fn why(ran: Output) -> String {
    let said = String::from_utf8(ran.stderr).unwrap();
    let waits = |line: &&str| line.starts_with("bark: waiting for bark-");
    let lines: Vec<_> = said.lines().filter(|line| !waits(line)).collect();
    lines.join("\n")
}

/// A `codex` that has no server `bark`, whatever it is asked, and notes how it was called.
const CODEX: &str = r#"#!/bin/sh
echo "$*" >> "$HOME/codex-calls"
echo "Error: No MCP server named 'bark' found." >&2
exit 1
"#;

/// Each agent program has its part of bark, and its name on the command line is that part's without `bark-`.
#[test]
fn one_agent_program_is_set_up_by_its_name() {
    place::extension("codex");
    let home = Home::with(SETTINGS);
    write_program(&home.path("bin/codex"), CODEX);
    let codex = |args: &[&str]| {
        let mut command = home.command(Path::new(BARK), args);
        run(command.env_remove("CODEX_HOME"))
    };
    let shown = said(codex(&["codex"]));
    assert!(shown.contains("bark needs a server in Codex"), "{shown}");
    let add = format!("codex mcp add bark -- {BARK} mcp");
    assert!(shown.contains(&add), "{shown}");
    // Before the option or after it.
    for args in [["codex", "--remove"], ["--remove", "codex"]] {
        assert_eq!(said(codex(&args)), "bark is not in Codex.\n");
    }
    // The part for Codex gets it and says what came of it: this `codex` adds nothing.
    let ran = codex(&["codex", "--write"]);
    assert_eq!(ran.status.code(), Some(1), "{ran:?}");
    let why = why(ran);
    assert!(why.starts_with("bark: `codex mcp add bark -- "), "{why}");
    let calls = fs::read_to_string(home.path("codex-calls")).unwrap();
    assert_eq!(
        calls.lines().last(),
        Some(add.strip_prefix("codex ").unwrap())
    );

    // Nothing of it went to Claude Code.
    assert_eq!(
        (home.read(), home.calls()),
        (SETTINGS.into(), String::new())
    );
    // Which has a name too, and without one it is still meant.
    assert_eq!(home.works(&["claude"]), home.works(&[]));
    home.works(&["claude", "--write"]);
    assert!(home.works(&[]).contains("already in Claude Code"));
    assert!(
        home.works(&["--remove", "claude"])
            .contains("no longer in Claude Code")
    );
    assert_eq!(home.read(), SETTINGS);
}

/// The name is somebody's text. It starts nothing, and it is not shown as it is.
#[test]
fn a_name_that_no_part_of_bark_has_is_refused() {
    let home = Home::with(SETTINGS);
    for name in [
        "zebra",
        "Claude",
        "bark-claude",
        "../bark-claude",
        "",
        "a\u{1b}[2Jb\nbark: c",
    ] {
        for args in [&[name][..], &[name, "--write"], &[name, "--remove"]] {
            let why = home.fails(args);
            assert!(
                why.starts_with("bark: no part of bark is for "),
                "{name:?}: {why}"
            );
            assert!(why.contains("`bark setup claude`"), "{name:?}: {why}");
            assert!(!why.contains('\u{1b}'), "{why:?}");
            assert_eq!(why.lines().count(), 1, "{why:?}");
        }
    }
    assert_eq!(
        (home.read(), home.calls()),
        (SETTINGS.into(), String::new())
    );
}

/// The folder next to bark is often one that other programs are in too. One with such a name is asked which one
/// it is, as for a report, and nothing else until it has said that it is a part of bark.
#[test]
fn a_program_with_such_a_name_that_is_no_part_of_bark_is_asked_nothing() {
    let home = Home::with(SETTINGS);
    let program = home.path("own/bark");
    fs::create_dir(home.path("own")).unwrap();
    place::copy(&program, &["claude"]);
    let notes = home.path("own/asked");
    let other = format!(
        "#!/bin/sh\necho \"$*\" >> '{}'\necho zebra 1.0\n",
        notes.display()
    );
    write_program(&home.path("own/bark-zebra"), &other);
    for args in [
        &["zebra"][..],
        &["zebra", "--write"],
        &["zebra", "--remove"],
    ] {
        let ran = run(&mut home.command(&program, args));
        assert_eq!(ran.status.code(), Some(1), "{ran:?}");
        let left = "bark: `bark-zebra` is left alone: not an extension of bark";
        assert_eq!(why(ran), left);
    }
    assert_eq!(fs::read_to_string(notes).unwrap(), "--version\n".repeat(3));
    // The one that is a part of bark still works from there.
    let shown = said(run(&mut home.command(&program, &["claude"])));
    assert!(shown.contains("Nothing has changed yet"), "{shown}");

    // A part that is there and cannot be run is not an unknown name: it gets a reason of its own.
    fs::write(home.path("own/bark-codex"), "").unwrap();
    let ran = run(&mut home.command(&program, &["codex"]));
    assert_eq!(ran.status.code(), Some(1), "{ran:?}");
    assert_eq!(why(ran), "bark: `bark-codex` is left alone: does not start");

    // Without the part for Claude Code, its name gets what no name gets: where it is missing and what brings it.
    fs::remove_file(home.path("own/bark-claude")).unwrap();
    for args in [&["claude"][..], &[]] {
        let ran = run(&mut home.command(&program, args));
        assert_eq!(ran.status.code(), Some(1), "{ran:?}");
        let why = why(ran);
        assert!(why.contains("`bark-claude` is missing"), "{args:?}: {why}");
        assert!(why.contains("install.sh"), "{args:?}: {why}");
    }
}
