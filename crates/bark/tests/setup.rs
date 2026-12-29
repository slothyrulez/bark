//! `bark setup`, against a folder and a `claude` of its own. Never against the real ones.

mod place;

use std::fs::{self, Permissions};
use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use bark_testkit::process::{copy_program, run, run_stopped_when, write_program};
use bark_testkit::terminal::Terminal;
use place::Place;
use serde_json::{Value, json};
use tempfile::TempDir;

/// A bark with its part for Claude Code next to it, and no other: `bark setup` without a name asks every part that
/// is there, and the tests here are about Claude Code. Next to the bark that Cargo built lie all parts, and one of
/// them would look for its agent program on the computer of whoever runs the tests.
const BARK: &str = concat!(env!("CARGO_TARGET_TMPDIR"), "/only-claude/bark");

/// What setup says where it finds none of the agent programs that it knows. Only then is one that is missing
/// spoken of.
const NONE: &str = "bark: bark finds no agent program that it knows: Claude Code, Codex, Antigravity, pi, OpenCode, Hermes\n";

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
        place::only("only-claude", &["claude"]);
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
        let mut command = Command::new(program);
        command.arg("setup").args(args);
        self.at_home(&mut command);
        command
    }

    fn at_home(&self, command: &mut Command) {
        let path = format!("{}:/usr/bin:/bin", self.path("bin").display());
        command
            .env("PATH", path)
            .envs(self.place.environment())
            .env("HOME", self.root.path())
            .env("CLAUDE_CONFIG_DIR", self.path("claude"))
            .stdin(Stdio::null());
    }

    /// The part for Claude Code, as bark starts it. How it ends says more than bark passes on.
    fn part(&self, args: &[&str]) -> Output {
        let mut command = Command::new(place::extension("claude"));
        command.args(["--bark", BARK, "setup"]).args(args);
        self.at_home(&mut command);
        run(&mut command)
    }

    fn servers(&self) -> PathBuf {
        self.path("claude/.claude.json")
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
    ] {
        assert!(shown.contains(part), "{part}: {shown}");
    }
    // How to have it done is said once, at the end, by bark and not by its part.
    let last = "\n\n`bark setup --write` adds what is missing, and `bark setup --remove` takes it out again.\n";
    assert!(shown.ends_with(last), "{shown}");
    assert_eq!(shown.matches("--write").count(), 1, "{shown}");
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

    assert_eq!(written(&home), with_ours(&home, SETTINGS));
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
    // Nobody says yes to it without knowing.
    let shown = home.works(&[]);
    let replaces = format!(
        "It would replace the server `bark` in {}, which starts /old/bark.\n",
        home.servers().display()
    );
    assert!(shown.contains(&replaces), "{shown}");
    let said = home.works(&["--write"]);
    let now =
        "bark is in Claude Code now, in place of the server that started /old/bark. Its node runs";
    assert!(said.starts_with(now), "{said}");
    let written: Value = serde_json::from_str(&home.read()).unwrap();
    let [start, stop, prompt] = hooks(BARK).map(|(_, group)| group);
    let expected = json!({"hooks": {
        "Stop": [{"hooks": [wait("notify")]}, stop],
        "SessionStart": [start],
        "UserPromptSubmit": [prompt],
    }, "permissions": {"allow": [rule(&home)]}});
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
        // By name too: then nobody looks before the part writes.
        for args in [&["--write"][..], &["claude", "--write"]] {
            let why = home.fails(args);
            assert!(why.contains("another server"), "{why}");
            assert_eq!(
                (home.read(), home.calls()),
                (SETTINGS.into(), String::new())
            );
        }
        // `--remove` takes out what is bark's, and names what stays.
        let stays = format!(
            "The server `bark` in {} is not bark's and stays: take it out by hand if it shall go.\n",
            home.path("claude/.claude.json").display()
        );
        let not_in = format!("bark is not in Claude Code.\n{stays}");
        assert_eq!(home.works(&["--remove"]), not_in);
        assert_eq!(home.read(), SETTINGS);

        // The hooks of bark, from before somebody took its name for theirs.
        fs::remove_file(home.path("claude/.claude.json")).unwrap();
        home.works(&["claude", "--write"]);
        assert_ne!(home.read(), SETTINGS);
        fs::write(home.path("claude/.claude.json"), server.to_string()).unwrap();
        let calls = home.calls();
        let gone = home.works(&["--remove"]);
        let first = "bark is no longer in Claude Code. Sessions that are open now keep it until they end.\n";
        assert_eq!(gone, format!("{first}{stays}"));
        assert_eq!(home.read(), SETTINGS);

        // Also without a `claude`, and that is not the 4 of nothing at all: bark shows it.
        fs::remove_file(home.path("bin/claude")).unwrap();
        assert_eq!(home.part(&["--remove"]).status.code(), Some(0));
        assert_eq!(home.works(&["--remove"]), not_in);
        assert_eq!(
            home.calls(),
            calls,
            "`claude` takes out whatever has the name"
        );
        let kept = fs::read_to_string(home.path("claude/.claude.json")).unwrap();
        assert_eq!(kept, server.to_string());
    }
}

#[test]
fn without_claude_nothing_changes() {
    let home = Home::with(SETTINGS);
    fs::remove_file(home.path("bin/claude")).unwrap();
    // Claude Code is the only agent program whose part is here, so there is none at all.
    assert_eq!(home.fails(&["--write"]), NONE);
    let why = home.fails(&["claude", "--write"]);
    let missing = "bark: bark finds no Claude Code to add its server to: `claude` is not on the PATH, so nothing \
        changed\n";
    assert_eq!(why, missing);
    let broken = "#!/bin/sh\necho broken >&2\nexit 1\n";
    write_program(&home.path("bin/claude"), broken);
    let why = home.fails(&["--write"]);
    assert!(why.contains("broken"), "{why}");
    assert_eq!(home.read(), SETTINGS);
    // Nothing is left of what was made ready for the hooks.
    assert_eq!(fs::read_dir(home.path("claude")).unwrap().count(), 1);
    assert!(home.place.nodes().is_empty());
}

/// Claude Code is needed only where the server has to change: somebody may reach theirs in a way that setup does
/// not see, and gets new hooks all the same. So what `setup` alone says, and how it ends, is what `--write` then
/// does, for each of these.
#[test]
fn what_it_shows_is_what_writing_then_does() {
    let entry = |command: &str| {
        let server = json!({"type": "stdio", "command": command, "args": ["mcp"], "env": {}});
        json!({"mcpServers": {"bark": server}}).to_string()
    };
    let hooked = || {
        let hooks: serde_json::Map<_, _> = hooks(BARK)
            .into_iter()
            .map(|(event, group)| (event.to_owned(), json!([group])))
            .collect();
        json!({"model": "opus", "hooks": hooks})
    };
    for server in [None, Some("/old/bark"), Some(BARK)] {
        for has_hooks in [true, false] {
            for has_claude in [true, false] {
                let case = format!("server {server:?}, hooks {has_hooks}, claude {has_claude}");
                let home = Home::with(SETTINGS);
                if has_hooks {
                    let mut settings = hooked();
                    settings["permissions"] = json!({"allow": [rule(&home)]});
                    fs::write(home.settings(), settings.to_string()).unwrap();
                }
                if let Some(command) = server {
                    fs::write(home.servers(), entry(command)).unwrap();
                }
                if !has_claude {
                    fs::remove_file(home.path("bin/claude")).unwrap();
                }
                let files = || {
                    let servers = fs::read_to_string(home.servers()).unwrap_or_default();
                    let folder = fs::read_dir(home.path("claude")).unwrap().count();
                    (home.read(), servers, home.calls(), folder)
                };
                let before = files();

                let needs_claude = server != Some(BARK);
                let expected = match (needs_claude, has_claude, has_hooks) {
                    (true, false, _) => 4,
                    (false, _, true) => 3,
                    _ => 0,
                };
                let shown = home.part(&[]);
                assert_eq!(shown.status.code(), Some(expected), "{case}: {shown:?}");
                assert!(shown.stderr.is_empty(), "{case}: {shown:?}");
                assert_eq!(files(), before, "{case}");
                assert!(home.place.nodes().is_empty(), "{case}");
                let shown = String::from_utf8(shown.stdout).unwrap();
                match expected {
                    0 => {
                        // Only what is missing.
                        let adds = shown.contains("claude mcp add --scope user bark -- ");
                        assert_eq!(adds, needs_claude, "{case}: {shown}");
                        assert_eq!(shown.contains("hook unread"), !has_hooks, "{case}: {shown}");
                        let replaces = shown.contains("It would replace the server `bark`");
                        assert_eq!(replaces, server == Some("/old/bark"), "{case}: {shown}");
                        let needs = match (needs_claude, has_hooks) {
                            (true, false) => {
                                "bark needs a server, hooks and a rule in Claude Code."
                            }
                            (true, true) => "bark needs a server in Claude Code.",
                            _ => "bark needs hooks and a rule in Claude Code.",
                        };
                        assert!(shown.starts_with(needs), "{case}: {shown}");
                    }
                    3 => assert_eq!(shown, "bark is already in Claude Code.\n", "{case}"),
                    _ => assert_eq!(
                        shown, "bark finds no Claude Code: `claude` is not on the PATH.\n",
                        "{case}"
                    ),
                }

                let wrote = home.part(&["--write"]);
                match expected {
                    4 => {
                        assert_eq!(wrote.status.code(), Some(1), "{case}: {wrote:?}");
                        let why = String::from_utf8(wrote.stderr).unwrap();
                        assert!(why.contains("`claude` is not on the PATH"), "{case}: {why}");
                        assert!(why.contains("nothing changed"), "{case}: {why}");
                        assert_eq!(files(), before, "{case}");
                        assert!(home.place.nodes().is_empty(), "{case}");
                    }
                    code => {
                        let said = said(wrote);
                        let first = match code {
                            0 => "bark is in Claude Code now",
                            _ => "bark is already in Claude Code.",
                        };
                        assert!(said.starts_with(first), "{case}: {said}");
                        assert_eq!(files() == before, code == 3, "{case}");
                        // And then it is all there, also for whoever asks without a `claude`.
                        let again = home.part(&[]);
                        assert_eq!(again.status.code(), Some(3), "{case}: {again:?}");
                        let calls = match (server, has_claude) {
                            (Some(BARK), _) => 0,
                            (None, true) => 1,
                            _ => 2,
                        };
                        assert_eq!(home.calls().lines().count(), calls, "{case}");
                    }
                }
            }
        }
    }
}

/// Whoever took Claude Code away must still get rid of bark's hooks, which need no `claude` to go. So they go
/// first.
#[test]
fn without_claude_its_hooks_are_still_taken_out() {
    let home = Home::with(SETTINGS);
    home.works(&["--write"]);
    let servers = fs::read_to_string(home.servers()).unwrap();
    fs::remove_file(home.path("bin/claude")).unwrap();
    let why = home.fails(&["--remove"]);
    assert_eq!(why.lines().count(), 1, "{why}");
    assert!(why.contains("`claude` is not on the PATH"), "{why}");
    assert!(why.contains("its server is still in"), "{why}");
    assert!(why.contains(".claude.json"), "{why}");
    assert_eq!(home.read(), SETTINGS);
    assert_eq!(fs::read_to_string(home.servers()).unwrap(), servers);
    // The same again: there is still something that it cannot take out.
    home.fails(&["--remove"]);

    // With only the hooks there, that is all of it.
    fs::remove_file(home.servers()).unwrap();
    write_program(&home.path("bin/claude"), CLAUDE);
    home.works(&["--write"]);
    fs::remove_file(home.servers()).unwrap();
    fs::remove_file(home.path("bin/claude")).unwrap();
    let said = home.works(&["--remove"]);
    assert!(said.contains("no longer in Claude Code"), "{said}");
    assert_eq!(home.read(), SETTINGS);

    // And a `claude` that fails holds the hooks up as little.
    write_program(&home.path("bin/claude"), CLAUDE);
    home.works(&["--write"]);
    write_program(&home.path("bin/claude"), "#!/bin/sh\nexit 1\n");
    let why = home.fails(&["--remove"]);
    // Half of it is done by then, and whoever reads why the rest failed must know that.
    assert!(why.starts_with("bark: bark has no hooks in "), "{why}");
    let failed = ", but its server is still in ";
    assert!(why.contains(failed), "{why}");
    assert!(
        why.contains("`claude mcp remove --scope user bark` failed"),
        "{why}"
    );
    assert_eq!(home.read(), SETTINGS);
}

/// Before `claude` is asked for anything, it is tried whether the settings can be written: what cannot be is found
/// while nothing has changed yet. Nothing is kept meanwhile. They are read and written after it, because `claude`
/// ran since.
#[test]
fn the_server_is_not_added_when_the_hooks_cannot_be_written() {
    // The settings are a link into a folder that this user may not write to. Whoever may do all can.
    if !rustix::process::geteuid().is_root() {
        for old in [None, Some(server_of("/old/bark"))] {
            let home = Home::new();
            fs::create_dir(home.path("closed")).unwrap();
            let real = home.path("closed/settings.json");
            fs::write(&real, SETTINGS).unwrap();
            symlink(&real, home.settings()).unwrap();
            if let Some(old) = &old {
                fs::write(home.servers(), old).unwrap();
            }
            fs::set_permissions(home.path("closed"), Permissions::from_mode(0o555)).unwrap();
            let why = home.fails(&["--write"]);
            fs::set_permissions(home.path("closed"), Permissions::from_mode(0o755)).unwrap();
            assert!(why.contains("closed/settings.json.bark-new"), "{why}");
            // Not even to take the old server out.
            assert_eq!(home.calls(), "", "{old:?}");
            assert_eq!(fs::read_to_string(home.servers()).ok(), old);
            assert_eq!(fs::read_to_string(&real).unwrap(), SETTINGS);
            assert_eq!(names(&home.path("closed")), ["settings.json"]);
            assert!(
                !home.copy().exists(),
                "nothing changed, so there is no before"
            );
        }
    }

    // Each run has a name of its own for what it writes, so what lies at another name is not in its way.
    let home = Home::with(SETTINGS);
    fs::create_dir(home.path("claude/settings.json.bark-new")).unwrap();
    home.works(&["--write"]);
    assert_eq!(written(&home), with_ours(&home, SETTINGS));
    fs::remove_dir(home.path("claude/settings.json.bark-new")).unwrap();
    assert_eq!(names(&home.path("claude")), IN_IT);

    // A `claude` that changes the settings while it adds the server: what it wrote stays.
    let home = Home::with(SETTINGS);
    write_program(&home.path("bin/claude"), &claude_that("", CHANGES));
    home.works(&["--write"]);
    let changed = SETTINGS.replace(r#""opus""#, r#""haiku""#);
    assert_eq!(written(&home), with_ours(&home, &changed));
    // Nothing was kept while `claude` ran, so the copy is of what bark's hooks were put into.
    assert_eq!(fs::read_to_string(home.copy()).unwrap(), changed);
    assert_eq!(names(&home.path("claude")), IN_IT);
}

/// What the folder of Claude Code holds when bark is in it, and nothing was left behind.
const IN_IT: [&str; 4] = [
    ".claude.json",
    "calls",
    "settings.json",
    "settings.json.before-bark",
];

/// Changes the settings as a `claude` may that adds a server, and gives them the mode that they had.
const CHANGES: &str = r#"if [ "$2" = add ]; then
    was=$CLAUDE_CONFIG_DIR/settings.json
    sed 's/"opus"/"haiku"/' "$was" > "$was.x" && rm -f "$was" && mv "$was.x" "$was" && chmod "${MODE:-600}" "$was"
fi
"#;

/// The stand-in for `claude`, with something that it does before its own work, when it has noted how it was
/// called, and something after it.
fn claude_that(first: &str, then: &str) -> String {
    let (noted, own) = CLAUDE.split_once("case").unwrap();
    format!("{noted}{first}case{own}{then}")
}

fn server_of(command: &str) -> String {
    let server = json!({"type": "stdio", "command": command, "args": ["mcp"], "env": {}});
    json!({"mcpServers": {"bark": server}}).to_string()
}

fn names(folder: &Path) -> Vec<String> {
    let names = fs::read_dir(folder).unwrap();
    let mut names: Vec<_> = names
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

fn written(home: &Home) -> Value {
    serde_json::from_str(&home.read()).unwrap()
}

/// These settings with the hooks and the rule of bark in them, once.
fn with_ours(home: &Home, settings: &str) -> Value {
    let mut expected: Value = serde_json::from_str(settings).unwrap();
    for (event, group) in hooks(BARK) {
        let groups = &mut expected["hooks"][event];
        match groups.as_array_mut() {
            Some(groups) => groups.push(group),
            None => *groups = json!([group]),
        }
    }
    expected["permissions"] = json!({"allow": [rule(home)]});
    expected
}

/// The one that lets sessions read what other agents sent.
fn rule(home: &Home) -> String {
    let data = &home.place.folders.data;
    let root = data.parent().unwrap().canonicalize().unwrap();
    format!("Read(/{}/data/files/**)", root.display())
}

/// The mode is the one that the file has when the hooks are put into it, which is after `claude` ran.
#[test]
fn the_mode_of_the_settings_stays_also_when_claude_changed_them() {
    // One that nobody may write to: the new file gets it, and is written all the same.
    let home = Home::with(SETTINGS);
    fs::set_permissions(home.settings(), Permissions::from_mode(0o444)).unwrap();
    write_program(&home.path("bin/claude"), &claude_that("", CHANGES));
    let mut command = home.command(Path::new(BARK), &["--write"]);
    said(run(command.env("MODE", "444")));
    let changed = SETTINGS.replace(r#""opus""#, r#""haiku""#);
    assert_eq!(written(&home), with_ours(&home, &changed));
    for file in [home.settings(), home.copy()] {
        assert_eq!(fs::metadata(&file).unwrap().mode() & 0o777, 0o444);
    }

    // Settings that `claude` made: they were not there before, and are somebody's all the same.
    let home = Home::new();
    let makes = r#"if [ "$2" = add ]; then
    echo '{"model": "opus"}' > "$CLAUDE_CONFIG_DIR/settings.json"
    chmod 640 "$CLAUDE_CONFIG_DIR/settings.json"
fi
"#;
    write_program(&home.path("bin/claude"), &claude_that("", makes));
    home.works(&["--write"]);
    assert_eq!(written(&home), with_ours(&home, r#"{"model": "opus"}"#));
    assert_eq!(
        fs::read_to_string(home.copy()).unwrap(),
        "{\"model\": \"opus\"}\n"
    );
    for file in [home.settings(), home.copy()] {
        assert_eq!(fs::metadata(&file).unwrap().mode() & 0o777, 0o640);
    }
}

/// Where the settings really are is found after `claude` ran: the hooks go into the file that Claude Code reads
/// then, not into the one that a link led to before.
#[test]
fn a_link_that_claude_replaces_with_a_file_is_not_followed() {
    let home = Home::new();
    let real = home.path("dotfiles.json");
    fs::write(&real, SETTINGS).unwrap();
    symlink(&real, home.settings()).unwrap();
    let replaces = r#"if [ "$2" = add ]; then
    was=$CLAUDE_CONFIG_DIR/settings.json
    cp "$was" "$was.x" && rm -f "$was" && mv "$was.x" "$was"
fi
"#;
    write_program(&home.path("bin/claude"), &claude_that("", replaces));
    home.works(&["--write"]);
    assert!(!home.settings().is_symlink());
    assert_eq!(written(&home), with_ours(&home, SETTINGS));
    assert_eq!(fs::read_to_string(real).unwrap(), SETTINGS);
    assert_eq!(names(&home.path("claude")), IN_IT);
}

/// Two that run at once each write a file of their own, and neither takes away what the other made.
#[test]
fn two_at_once_both_put_bark_there() {
    for round in 0..3 {
        let home = Home::with(SETTINGS);
        // Both are held inside `claude`, so each has read the settings before the other wrote them. The real one
        // never leaves its file there in part, so this one does not either.
        let waits = r#": > "$HOME/arrived.$$"
while [ ! -e "$HOME/go" ]; do sleep 0.05; done
"#;
        let whole = r#"mv "$CLAUDE_CONFIG_DIR/.claude.json.$$" "$CLAUDE_CONFIG_DIR/.claude.json"
"#;
        let own = claude_that(waits, whole).replace(
            r#"esac > "$CLAUDE_CONFIG_DIR/.claude.json""#,
            r#"esac > "$CLAUDE_CONFIG_DIR/.claude.json.$$""#,
        );
        assert!(own.contains(".claude.json.$$\"\nmv"), "{own}");
        write_program(&home.path("bin/claude"), &own);
        let start = || {
            let mut command = home.command(Path::new(BARK), &["--write"]);
            command.stdout(Stdio::piped()).stderr(Stdio::piped());
            command.spawn().unwrap()
        };
        let both = [start(), start()];
        let arrived = || {
            let arrived = names(home.root.path());
            arrived
                .iter()
                .filter(|name| name.starts_with("arrived."))
                .count()
        };
        let since = std::time::Instant::now();
        while arrived() < 2 {
            assert!(since.elapsed().as_secs() < 60, "round {round}");
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        fs::write(home.path("go"), "").unwrap();
        for one in both {
            let ran = one.wait_with_output().unwrap();
            assert!(ran.status.success(), "round {round}: {ran:?}");
        }
        assert_eq!(written(&home), with_ours(&home, SETTINGS), "round {round}");
        assert_eq!(
            fs::read_to_string(home.copy()).unwrap(),
            SETTINGS,
            "round {round}"
        );
        assert_eq!(names(&home.path("claude")), IN_IT, "round {round}");
    }
}

/// Runs this, and puts `theirs` in the place of the file while the new one of bark is still in part: it gets its mode only when
/// all of it is there, and the file has another one than `0o600`. So that was before bark's last look at the file. `None` if it
/// was too fast for that.
fn saved_during(command: &mut Command, file: &Path, theirs: &str) -> Option<Output> {
    let folder = file.parent().unwrap();
    let ready = folder.join("theirs");
    fs::write(&ready, theirs).unwrap();
    fs::set_permissions(&ready, fs::Permissions::from_mode(0o644)).unwrap();
    fs::set_permissions(file, fs::Permissions::from_mode(0o644)).unwrap();
    let in_part = || {
        let there = fs::read_dir(folder).unwrap().map(Result::unwrap);
        let mut new = there.filter(|it| it.file_name().to_string_lossy().contains(".bark-new."));
        new.any(|it| it.metadata().is_ok_and(|it| it.mode() & 0o777 == 0o600))
    };
    let saves = || fs::rename(&ready, file).unwrap();
    let (ran, saved) = run_stopped_when(command, in_part, saves);
    saved.then_some(ran)
}

/// Claude Code writes its settings too, and so does its user. What they save while bark writes stays, and bark's hooks are
/// put into that. Also where there is no copy from before yet: it is then of what they saved.
#[test]
fn what_somebody_saves_while_it_writes_the_settings_is_not_lost() {
    // Long, so that writing it takes a while on every disk.
    let long = SETTINGS.replace("\"1\"", &format!("\"{}\"", "1".repeat(2_000_000)));
    let saved = |has_copy: bool, change: &str| {
        let home = Home::with(&long);
        fs::write(home.servers(), server_of(BARK)).unwrap();
        if change == "--remove" {
            home.works(&["--write"]);
        }
        if has_copy {
            fs::write(home.copy(), "before").unwrap();
        }
        let theirs = home.read().replace("\"opus\"", "\"haiku\"");
        // The part itself: it is the one to stop, and not the bark that waits for it.
        let mut part = Command::new(place::extension("claude"));
        part.args(["--bark", BARK, "setup", change]);
        home.at_home(&mut part);
        let ran = saved_during(&mut part, &home.settings(), &theirs)?;
        assert!(ran.status.success(), "{ran:?}");
        Some((home, theirs))
    };
    for (has_copy, change) in [(false, "--write"), (true, "--write"), (true, "--remove")] {
        let (home, theirs) = (0..100)
            .find_map(|_| saved(has_copy, change))
            .expect("it was always too fast");
        let expected = long.replace("\"opus\"", "\"haiku\"");
        let expected = match change {
            "--write" => with_ours(&home, &expected),
            _ => serde_json::from_str(&expected).unwrap(),
        };
        // Not with what they hold: that is long.
        assert!(written(&home) == expected, "{change}, {has_copy}");
        let copy = fs::read_to_string(home.copy()).unwrap();
        let before = if has_copy { "before" } else { &theirs };
        assert!(copy == before, "{change}, {has_copy}: the copy");
        let mut left = names(&home.path("claude"));
        left.retain(|name| name != "calls");
        assert_eq!(
            left,
            [".claude.json", "settings.json", "settings.json.before-bark"]
        );
    }
}

/// What it writes is always a file that was not there before. So nothing is written through a link that somebody
/// put at that very name, and a file that an ended run left there holds up nobody: the next name is taken. The
/// stand-in knows the name, because it is started by the program that writes.
#[test]
fn what_lies_at_the_name_of_its_new_file_is_left_alone() {
    for name in ["settings.json.bark-new", "settings.json.before-bark"] {
        for (puts, held) in [
            ("ln -s \"$CLAUDE_CONFIG_DIR/elsewhere\"", None),
            ("echo left >", Some("left\n")),
        ] {
            let home = Home::with(SETTINGS);
            let plants = format!(
                "if [ \"$2\" = add ]; then\n    {puts} \"$CLAUDE_CONFIG_DIR/{name}.$PPID\"\nfi\n"
            );
            write_program(&home.path("bin/claude"), &claude_that("", &plants));
            home.works(&["--write"]);
            assert!(!home.path("claude/elsewhere").exists(), "{name}");
            assert!(!home.settings().is_symlink(), "{name}");
            assert_eq!(written(&home), with_ours(&home, SETTINGS), "{name}");
            assert!(fs::symlink_metadata(home.copy()).unwrap().is_file());
            assert_eq!(fs::read_to_string(home.copy()).unwrap(), SETTINGS);
            // What was put there is still there as it was, and nothing else is left.
            let mut others = names(&home.path("claude"));
            others.retain(|other| !IN_IT.contains(&other.as_str()));
            let [other] = &others[..] else {
                panic!("{name}: {others:?}");
            };
            let number = other.strip_prefix(&format!("{name}.")).expect(other);
            assert!(number.bytes().all(|sign| sign.is_ascii_digit()), "{other}");
            let other = home.path("claude").join(other);
            assert_eq!(fs::read_to_string(&other).ok().as_deref(), held, "{name}");
        }
    }
}

/// A new file is this user's alone until all of it is there, and is taken away when it cannot get whole.
#[test]
fn a_new_file_that_does_not_get_whole_is_closed_to_others_or_gone() {
    let big = SETTINGS.replace("\"opus\"", &format!("\"{}\"", "opus ".repeat(2000)));
    // With no file allowed to grow past a few hundred bytes. The server is there, so `claude` is not needed.
    let limited = |home: &Home, first: &str| {
        let script = format!("{first}ulimit -c 0; ulimit -f 1; exec \"$0\" setup --write");
        let mut command = Command::new("/bin/sh");
        command.args(["-c", &script, BARK]);
        home.at_home(&mut command);
        run(&mut command)
    };
    let home = || {
        let home = Home::with(&big);
        fs::set_permissions(home.settings(), Permissions::from_mode(0o644)).unwrap();
        fs::write(home.servers(), server_of(BARK)).unwrap();
        home
    };

    // The system ends the run that writes too much, here while it keeps the copy from before.
    let one = home();
    let ran = limited(&one, "");
    assert!(!ran.status.success(), "{ran:?}");
    let mut left = names(&one.path("claude"));
    left.retain(|name| name.starts_with("settings.json.before-bark"));
    let [part] = &left[..] else {
        panic!("{left:?}");
    };
    assert_ne!(part, "settings.json.before-bark");
    let part = fs::metadata(one.path("claude").join(part)).unwrap();
    assert!(part.len() < big.len() as u64);
    assert_eq!(part.mode() & 0o777, 0o600);
    assert_eq!(one.read(), big);

    // Where the system only refuses, the new settings are taken away again.
    let two = home();
    fs::write(two.copy(), "before").unwrap();
    let ran = limited(&two, "trap '' XFSZ; ");
    assert_eq!(ran.status.code(), Some(1), "{ran:?}");
    let why = String::from_utf8(ran.stderr).unwrap();
    assert!(why.contains("settings.json.bark-new."), "{why}");
    assert_eq!(
        names(&two.path("claude")),
        [".claude.json", "settings.json", "settings.json.before-bark"]
    );
    assert_eq!(two.read(), big);
}

/// After the first change, whatever fails then: how the server stands is read from the file, and said with what
/// failed. Not taken from the word of `claude`.
#[test]
fn what_is_done_is_said_when_it_stops_half_way() {
    let old = server_of("/old/bark");
    let fails = |at: &str| format!("[ \"$2\" = {at} ] && {{ echo broken >&2; exit 1; }}\n");
    let stands = |claude: &str| {
        let home = Home::with(SETTINGS);
        fs::write(home.servers(), &old).unwrap();
        write_program(&home.path("bin/claude"), claude);
        home
    };
    let remove = "mcp remove --scope user bark\n";
    let add = format!("mcp add --scope user bark -- {BARK} mcp\n");

    // The old server could not be taken out: bark's is not added over it.
    let home = stands(&claude_that(&fails("remove"), ""));
    let why = home.fails(&["--write"]);
    assert!(
        why.starts_with("bark: the server that started /old/bark is still in "),
        "{why}"
    );
    assert!(
        why.contains(", so nothing changed. `claude mcp remove"),
        "{why}"
    );
    assert!(why.ends_with("\n    broken\n"), "{why}");
    assert_eq!(home.calls(), remove);
    assert_eq!(fs::read_to_string(home.servers()).unwrap(), old);
    assert_eq!(home.read(), SETTINGS);

    // It was taken out, and bark's could not be added.
    let home = stands(&claude_that(&fails("add"), ""));
    let why = home.fails(&["--write"]);
    assert!(
        why.starts_with("bark: the server that started /old/bark is out of "),
        "{why}"
    );
    assert!(
        why.contains(" now, and bark's is not in it. `claude mcp add"),
        "{why}"
    );
    assert_eq!(home.calls(), format!("{remove}{add}"));
    assert_eq!(home.read(), SETTINGS);
    assert_eq!(
        names(&home.path("claude")),
        [".claude.json", "calls", "settings.json"]
    );

    // Nothing was there, and nothing is: that is said too.
    let home = Home::with(SETTINGS);
    write_program(&home.path("bin/claude"), &claude_that(&fails("add"), ""));
    let why = home.fails(&["--write"]);
    assert!(why.starts_with("bark: bark's server is not in "), "{why}");
    assert!(
        why.contains(", so nothing changed. `claude mcp add"),
        "{why}"
    );

    // `claude` added the server and then failed: the file counts, and bark is in.
    let home = stands(&claude_that("", "[ \"$2\" != add ]\n"));
    let done = home.works(&["--write"]);
    assert!(
        done.contains("in place of the server that started /old/bark"),
        "{done}"
    );
    assert_eq!(home.calls(), format!("{remove}{add}"));
    assert_eq!(written(&home), with_ours(&home, SETTINGS));

    // And the same when it takes bark out.
    write_program(&home.path("bin/claude"), &claude_that("", "exit 1\n"));
    let done = home.works(&["--remove"]);
    assert!(done.contains("no longer in Claude Code"), "{done}");
    assert_eq!(home.read(), SETTINGS);

    // `claude` says that it went well and did nothing: the file counts then too.
    let nothing = "#!/bin/sh\nexit 0\n";
    let home = Home::with(SETTINGS);
    write_program(&home.path("bin/claude"), nothing);
    let why = home.fails(&["--write"]);
    assert!(why.starts_with("bark: bark's server is not in "), "{why}");
    assert!(
        why.contains(", so nothing changed. `claude mcp add "),
        "{why}"
    );
    assert!(
        why.ends_with(" mcp` ended as if it had gone well\n"),
        "{why}"
    );
    assert_eq!(home.read(), SETTINGS);
    let home = stands(nothing);
    let well = "`claude mcp remove --scope user bark` ended as if it had gone well\n";
    let why = home.fails(&["--write"]);
    assert!(
        why.starts_with("bark: the server that started /old/bark is still in "),
        "{why}"
    );
    assert!(
        why.ends_with(&format!(", so nothing changed. {well}")),
        "{why}"
    );
    let why = home.fails(&["--remove"]);
    assert!(why.starts_with("bark: bark has no hooks in "), "{why}");
    assert!(why.contains(", but its server is still in "), "{why}");
    assert!(why.ends_with(&format!(". {well}")), "{why}");
    assert_eq!(fs::read_to_string(home.servers()).unwrap(), old);

    // It says that it could not take the old one out, and the old one is out: bark's is added.
    let home = stands(&claude_that(
        "",
        "if [ \"$2\" = remove ]; then exit 1; fi\n",
    ));
    home.works(&["--write"]);
    assert_eq!(home.calls(), format!("{remove}{add}"));
    assert_eq!(written(&home), with_ours(&home, SETTINGS));

    // It took the old one out and left what bark cannot read, or what is not bark's. Then something did change.
    let unknown = "bark cannot tell how its server stands: ";
    for (leaves, stands_now) in [
        ("{", unknown),
        (r#"{"mcpServers":[]}"#, unknown),
        (
            r#"{"mcpServers":{"bark":{"command":"x"}}}"#,
            "another server has the name bark. ",
        ),
    ] {
        let breaks = format!(
            "if [ \"$2\" = add ]; then echo '{leaves}' > \"$CLAUDE_CONFIG_DIR/.claude.json\"; exit 1; fi\n"
        );
        let home = stands(&claude_that(&breaks, ""));
        let why = home.fails(&["--write"]);
        assert!(
            why.starts_with("bark: the server that started /old/bark is out of "),
            "{why}"
        );
        assert!(why.contains(&format!(" now, and {stands_now}")), "{why}");
        assert!(why.contains(". `claude mcp add "), "{why}");
        assert!(!why.contains("nothing changed"), "{why}");
        assert_eq!(home.read(), SETTINGS);
    }

    // Or what starts another bark: that one is not the one from before, which is out.
    let other = server_of("/other/bark").replace('"', "\\\"");
    let puts = format!(
        "if [ \"$2\" = add ]; then echo \"{other}\" > \"$CLAUDE_CONFIG_DIR/.claude.json\"; exit 1; fi\n"
    );
    let home = stands(&claude_that(&puts, ""));
    let why = home.fails(&["--write"]);
    assert!(
        why.starts_with("bark: the server that started /old/bark is out of "),
        "{why}"
    );
    let there = " now, and one that starts /other/bark is there, not bark's. `claude mcp add ";
    assert!(why.contains(there), "{why}");
    assert!(!why.contains("nothing changed"), "{why}");

    // And when it takes bark out: not "is still in", which nobody can tell.
    let home = Home::with(SETTINGS);
    home.works(&["--write"]);
    let breaks = "echo '{' > \"$CLAUDE_CONFIG_DIR/.claude.json\"\nexit 1\n";
    write_program(&home.path("bin/claude"), &claude_that(breaks, ""));
    let why = home.fails(&["--remove"]);
    assert!(why.starts_with("bark: bark has no hooks in "), "{why}");
    let cannot = " now, and bark cannot tell whether its server is still there: ";
    assert!(why.contains(cannot), "{why}");
    assert!(!why.contains("is still in"), "{why}");
    assert!(!why.contains("nothing changed"), "{why}");
    assert!(
        why.contains(". `claude mcp remove --scope user bark` failed"),
        "{why}"
    );
    assert_eq!(home.read(), SETTINGS);

    // The server is in, and then the hooks cannot be written. Whoever may do all can write them.
    if rustix::process::geteuid().is_root() {
        return;
    }
    let closes = "if [ \"$2\" = add ]; then chmod 555 \"$CLAUDE_CONFIG_DIR\"; fi\n";
    let home = stands(&claude_that("", closes));
    let why = home.fails(&["--write"]);
    fs::set_permissions(home.path("claude"), Permissions::from_mode(0o755)).unwrap();
    assert!(why.starts_with("bark: bark's server is in "), "{why}");
    assert!(why.contains(" now, but its hooks are not in "), "{why}");
    assert!(why.contains("settings.json.before-bark"), "{why}");
    assert!(
        why.ends_with("`bark setup claude --write` finishes it\n"),
        "{why}"
    );
    assert_eq!(why.lines().count(), 1, "{why}");
    assert_eq!(home.read(), SETTINGS);
    // And so it does.
    write_program(&home.path("bin/claude"), CLAUDE);
    home.works(&["--write"]);
    assert_eq!(home.calls(), format!("{remove}{add}"));
    assert_eq!(written(&home), with_ours(&home, SETTINGS));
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

    // The same for whatever else `claude mcp add` would not write again. What Claude Code 2.1.358 writes by
    // itself is nobody's: a `type` of `stdio` and an empty `env`.
    let entry = |more: Value| {
        let mut server = json!({"command": "/old/bark", "args": ["mcp"]});
        server
            .as_object_mut()
            .unwrap()
            .extend(more.as_object().unwrap().clone());
        json!({"mcpServers": {"bark": server}}).to_string()
    };
    for (more, named) in [
        (json!({"timeout": 5}), "`timeout`"),
        (json!({"type": "sse"}), "`type`"),
        (json!({"env": []}), "`env`"),
        (
            json!({"zebra\nbark: x": 1, "alwaysAllow": [], "env": {"A": "1"}, "type": "stdio"}),
            r"`alwaysAllow`, `env`, `'zebra\nbark: x'`",
        ),
    ] {
        fs::write(home.servers(), entry(more)).unwrap();
        // Without a name, setup asks the part first what it would do, and the part cannot say.
        let out = "bark leaves Claude Code out";
        for (args, lead, changed) in [
            (&[][..], out, ""),
            (&["--write"], out, ""),
            (&["claude"], "bark", ""),
            (&["claude", "--write"], "bark", ", so nothing changed"),
        ] {
            let why = home.fails(args);
            let left = format!(
                "{lead}: the server `bark` in {} starts /old/bark, and it is left alone{changed}: somebody set \
                {named} for it, which `claude mcp add` would drop. `bark setup claude --remove` takes it out\n",
                home.servers().display()
            );
            assert_eq!(why, left);
        }
        assert_eq!(
            (home.read(), home.calls().lines().count()),
            (SETTINGS.into(), 1)
        );
    }
    fs::write(home.servers(), entry(json!({"type": "stdio", "env": {}}))).unwrap();
    assert!(home.works(&[]).contains("It would replace"));
    home.works(&["--remove"]);

    fs::write(home.path("claude/.claude.json"), server(BARK)).unwrap();
    home.works(&["--write"]);
    assert_eq!(
        home.calls().lines().count(),
        2,
        "only the two removals before"
    );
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

    // Nothing is to do, so nobody misses a `claude`.
    fs::remove_file(home.path("bin/claude")).unwrap();
    assert_eq!(ends(&[]), same);
    fs::remove_file(home.servers()).unwrap();
    let absent = "bark finds no Claude Code: `claude` is not on the PATH.\n";
    assert_eq!(ends(&["claude"]), (Some(0), absent.to_owned()));
    // Nor is a file that cannot be read a fault of somebody who has no Claude Code.
    fs::write(home.settings(), "[").unwrap();
    assert_eq!(ends(&["claude"]), (Some(0), absent.to_owned()));
    // Without a name there is nothing that setup could do then, and that is one.
    assert_eq!(home.fails(&[]), NONE);

    // With one, what it cannot do is a fault, as always.
    write_program(&home.path("bin/claude"), CLAUDE);
    let why = home.fails(&[]);
    assert!(why.contains("is left alone"), "{why}");
}

/// Something ended the part that only shows, before it was done. What it had shown until then is nothing that
/// anybody could say yes to.
#[test]
fn a_part_that_is_ended_before_it_is_done_is_a_fault() {
    let home = Home::with(SETTINGS);
    let program = home.path("own/bark");
    fs::create_dir(home.path("own")).unwrap();
    place::copy(&program, &[]);
    let zebra = |does: &str| {
        let version = "[ \"$1\" = --version ] && { echo 'bark-zebra 0.2.0'; echo 'bark extension 1'; exit 0; }";
        write_program(
            &home.path("own/bark-zebra"),
            &format!("#!/bin/sh\n{version}\n{does}\n"),
        );
    };
    zebra("echo half\nkill -KILL $$");
    let ran = run(&mut home.command(&program, &["zebra"]));
    assert_eq!(ran.status.code(), Some(1), "{ran:?}");
    assert_eq!(
        why(ran),
        "bark: `bark-zebra` was ended before it was done, by signal 9"
    );
    // How it ends otherwise is its own word.
    zebra("exit 7");
    let ran = run(&mut home.command(&program, &["zebra"]));
    assert_eq!(ran.status.code(), Some(7), "{ran:?}");
}

/// Only a missing file is missing. One that is there and does not start has another fault, and installing again
/// may not mend it.
#[test]
fn a_second_program_that_does_not_start_is_not_said_to_be_missing() {
    let home = Home::with(SETTINGS);
    let program = home.path("own/bark");
    fs::create_dir(home.path("own")).unwrap();
    place::copy(&program, &[]);
    fs::write(home.path("own/bark-claude"), "").unwrap();
    for args in [&[][..], &["--write"], &["--remove"]] {
        let ran = run(&mut home.command(&program, args));
        assert_eq!(ran.status.code(), Some(1), "{ran:?}");
        let why = why(ran);
        let left = "bark leaves Claude Code out: `bark-claude` is left alone: does not start";
        assert_eq!(why, left);
    }
}

/// Where Claude Code has the older file for its servers, `claude mcp` changes that one. Setup reads the same one
/// after it, so it sees what was done.
#[test]
fn it_goes_in_and_out_where_claude_code_has_its_older_file() {
    let home = Home::with(SETTINGS);
    let old = home.path("claude/.config.json");
    fs::write(&old, "{\"numStartups\":3}\n").unwrap();
    write_program(
        &home.path("bin/claude"),
        &CLAUDE.replace("/.claude.json", "/.config.json"),
    );
    home.works(&["--write"]);
    assert!(fs::read_to_string(&old).unwrap().contains(BARK));
    assert!(!home.servers().exists());
    assert_eq!(home.works(&[]), "bark is already in Claude Code.\n");
    let said = home.works(&["--remove"]);
    assert!(said.contains("no longer in Claude Code"), "{said}");
    assert_eq!(fs::read_to_string(&old).unwrap(), "{\"mcpServers\":{}}\n");
    assert_eq!(home.read(), SETTINGS);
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

/// A `codex` that keeps the one server that it is given, as Codex 0.180.0 does. The tests of `bark-codex` have one
/// that does more.
const CODEX_KEEPS: &str = r#"#!/bin/sh
kept=$HOME/.codex/bark.json
case "$2" in
get) [ -f "$kept" ] || { echo "Error: No MCP server named 'bark' found." >&2; exit 1; }; cat "$kept" ;;
add)
    echo "{\"name\":\"bark\",\"enabled\":true,\"disabled_reason\":null,\"transport\":{\"type\":\"stdio\",
        \"command\":\"$5\",\"args\":[\"$6\"],\"env\":null,\"env_vars\":[],\"cwd\":null},
        \"enabled_tools\":null,\"disabled_tools\":null,\"startup_timeout_sec\":null,
        \"tool_timeout_sec\":null}" > "$kept"
    printf '[mcp_servers.bark]\ncommand = "%s"\nargs = ["%s"]\n' "$5" "$6" > "$HOME/.codex/config.toml"
    ;;
remove) rm "$kept" "$HOME/.codex/config.toml" ;;
esac
"#;

/// An `agy` that keeps no other server than the one that it is given, as Antigravity 1.6.4 does. The tests of
/// `bark-agy` have one that does more.
const AGY_KEEPS: &str = r#"#!/bin/sh
file=$HOME/.gemini/config/mcp_config.json
case "$2" in
add)
    mkdir -p "$HOME/.gemini/config"
    printf '{\n  "mcpServers": {\n    "bark": {\n      "args": [\n        "%s"\n      ],\n      "command": "%s",\n      "disabled": false\n    }\n  }\n}\n' "$6" "$5" > "$file"
    ;;
remove) printf '{\n  "mcpServers": {}\n}\n' > "$file" ;;
esac
"#;

/// The real parts together. The reference shows how that looks for Claude Code with bark, Codex without, and no
/// Antigravity, no pi, no OpenCode and no Hermes, so its example is what comes here.
#[test]
fn the_real_parts_go_together() {
    let all = ["claude", "codex", "agy", "pi", "opencode", "hermes"];
    let bark = place::only("every-part", &all).join("bark");
    let home = Home::with(SETTINGS);
    write_program(&home.path("bin/codex"), CODEX_KEEPS);
    fs::create_dir(home.path(".codex")).unwrap();
    let setup = |args: &[&str]| {
        let mut command = home.command(&bark, args);
        command
            .env_remove("CODEX_HOME")
            .env_remove("PI_CODING_AGENT_DIR")
            .env_remove("OPENCODE_CONFIG_DIR")
            .env_remove("HERMES_HOME")
            .env_remove("XDG_CONFIG_HOME");
        command
    };
    let works = |args: &[&str]| said(run(&mut setup(args)));

    // Each plan is what its part says alone, without the last line, which stands once for all.
    let alone = |word: &str| {
        let shown = works(&[word]);
        let (plan, _) = shown.rsplit_once("\n\n").unwrap();
        plan.to_owned()
    };
    let shown = works(&[]);
    let plans = format!(
        "== Claude Code\n\n{}\n\n== Codex\n\n{}\n\n`bark setup --write` adds all of it",
        alone("claude"),
        alone("codex")
    );
    assert!(shown.starts_with(&plans), "{shown}");
    assert_eq!(shown.lines().last().unwrap().matches("--write").count(), 2);

    works(&["claude", "--write"]);
    let page = bark_testkit::reference::page();
    let part = bark_testkit::reference::part(&page, "### `bark setup`");
    let example = part.split("```\n").nth(1).unwrap();
    let example = example.strip_prefix("$ bark setup --write\n").unwrap();
    let example = example
        .replace("/home/you/.local/bin/bark", bark.to_str().unwrap())
        .replace("/home/you", home.root.path().to_str().unwrap());
    let terminal = Terminal::new();
    let mut command = setup(&["--write"]);
    terminal.gives(&mut command);
    let seen = terminal.run(&mut command, &[("[y/N] ", "y\n")]);
    assert_eq!(seen.terminal, example);
    assert_eq!(seen.status.code(), Some(0));

    // Codex's part also says whether bark wakes its sessions, as it did in the example.
    let wakes = example.lines().last().unwrap();
    assert!(wakes.starts_with("bark wakes an idle Codex session"));
    let all_in = format!("bark is already in Claude Code.\nbark is already in Codex.\n{wakes}\n");
    assert_eq!(works(&["--write"]), all_in);

    // Somebody installs Antigravity later.
    write_program(&home.path("bin/agy"), AGY_KEEPS);
    let plan = alone("agy");
    assert!(plan.starts_with("bark needs a server, a hook and a rule in Antigravity."));
    let last = "`bark setup --write` adds what is missing, and `bark setup --remove` takes it out again.\n";
    assert_eq!(works(&[]), format!("{all_in}\n{plan}\n\n{last}"));
    let wrote = works(&["--write"]);
    assert!(
        wrote.starts_with(&format!("{all_in}\nbark is in Antigravity now.")),
        "{wrote}"
    );
    // So does Antigravity's part.
    let not_woken = plan.lines().last().unwrap();
    assert!(not_woken.starts_with("bark does not wake an Antigravity window"));
    let all_in = format!("{all_in}bark is already in Antigravity.\n{not_woken}\n");
    assert_eq!(works(&[]), all_in);

    // And pi, whose part writes a file of its own and needs the program only to know that it is there.
    write_program(&home.path("bin/pi"), "#!/bin/sh\nexit 1\n");
    let plan = alone("pi");
    assert!(plan.starts_with("bark needs a file in pi."), "{plan}");
    assert_eq!(works(&[]), format!("{all_in}\n{plan}\n\n{last}"));
    let wrote = works(&["--write"]);
    let now = format!("{all_in}\nbark is in pi now.");
    assert!(wrote.starts_with(&now), "{wrote}");
    let script = fs::read_to_string(home.path(".pi/agent/extensions/bark.js")).unwrap();
    assert!(script.contains(bark.to_str().unwrap()), "{script}");
    // Its part says that too, as Codex's does.
    let wakes = "bark wakes an idle window of pi when mail comes for it. Each time is a turn on your account. `bark-pi \
        setup --write --no-wake` turns that off, in ";
    let switch = home.path(".pi/agent/bark.toml");
    let all_in = format!(
        "{all_in}bark is already in pi.\n{wakes}{}.\n",
        switch.display()
    );
    assert_eq!(works(&[]), all_in);

    // And OpenCode, which has two files of bark's.
    let opencode = "#!/bin/sh\necho opencode v2.6.7\n";
    write_program(&home.path("bin/opencode"), opencode);
    let plan = alone("opencode");
    assert!(
        plan.starts_with("bark needs a plugin in OpenCode."),
        "{plan}"
    );
    assert_eq!(works(&[]), format!("{all_in}\n{plan}\n\n{last}"));
    let wrote = works(&["--write"]);
    let now = format!("{all_in}\nbark is in OpenCode now.");
    assert!(wrote.starts_with(&now), "{wrote}");
    let plugin = home.path(".config/opencode/plugins/bark");
    let script = fs::read_to_string(plugin.join("server.js")).unwrap();
    assert!(script.contains(bark.to_str().unwrap()), "{script}");
    let sleeps = home.path(".config/opencode/bark.toml");
    let all_in = works(&[]);
    assert!(all_in.ends_with(&format!(" turns that off, in {}.\n", sleeps.display())));

    // And Hermes, whose own commands change its settings.
    let hermes = include_str!("../../../extensions/bark-hermes/tests/place/hermes.py");
    write_program(&home.path("bin/hermes"), hermes);
    let plan = alone("hermes");
    assert!(plan.starts_with("bark needs a plugin in Hermes."), "{plan}");
    assert_eq!(works(&[]), format!("{all_in}\n{plan}\n\n{last}"));
    let wrote = works(&["--write"]);
    let now = format!("{all_in}\nbark is in Hermes now.");
    assert!(wrote.starts_with(&now), "{wrote}");
    let code = home.path(".hermes/plugins/bark/__init__.py");
    let text = fs::read_to_string(&code).unwrap();
    assert!(text.contains(bark.to_str().unwrap()), "{text}");

    // Without its program, the part takes out its hook and its rule, and says what stays. The others are out all the same.
    fs::rename(home.path("bin/agy"), home.path("agy")).unwrap();
    let ran = run(&mut setup(&["--remove"]));
    assert_eq!(ran.status.code(), Some(1), "{ran:?}");
    let left = why(ran);
    assert!(left.starts_with("bark: `agy` is not on the PATH"), "{left}");
    let rule = home.path(".gemini/antigravity-cli/settings.json");
    let gone = format!(
        ". The hook is out. bark's rule for received files is out of {}",
        rule.display()
    );
    assert!(left.ends_with(&gone), "{left}");
    assert_eq!(home.read(), SETTINGS);
    assert!(!home.path(".codex/bark.json").exists());
    fs::rename(home.path("agy"), home.path("bin/agy")).unwrap();
    let out = works(&["--remove"]);
    let gone =
        "bark is not in Claude Code.\nbark is not in Codex.\nbark is no longer in Antigravity.";
    assert!(!home.path(".pi/agent/extensions/bark.js").exists());
    assert!(out.starts_with(gone), "{out}");
    assert!(!home.path(".codex/bark.toml").exists() && !switch.exists());
    assert!(!plugin.exists() && !sleeps.exists() && !code.exists());
    // And where there is none of them any more, nobody is told of a fault in one.
    for program in all {
        fs::remove_file(home.path("bin").join(program)).unwrap();
    }
    let none = why(run(&mut setup(&["--remove"])));
    assert_eq!(
        none,
        "bark: bark finds no agent program that it knows: Claude Code, Codex, Antigravity, pi, OpenCode, Hermes"
    );
}

/// Each agent program has its part of bark, and its name on the command line is that part's without `bark-`.
#[test]
fn one_agent_program_is_set_up_by_its_name() {
    // A bark of its own, with both parts. Its `codex` comes first on the PATH, and what Codex keeps is in this home.
    let both = place::only("claude-and-codex", &["claude", "codex"]).join("bark");
    let both = both.to_str().unwrap();
    let home = Home::with(SETTINGS);
    write_program(&home.path("bin/codex"), CODEX);
    let codex = |args: &[&str]| {
        let mut command = home.command(Path::new(both), args);
        run(command.env_remove("CODEX_HOME"))
    };
    let shown = said(codex(&["codex"]));
    assert!(shown.contains("bark needs a server in Codex"), "{shown}");
    let add = format!("codex mcp add bark -- {both} mcp");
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
    // After that fault bark asks the part once more how it stands, for what it keeps of it.
    let calls = fs::read_to_string(home.path("codex-calls")).unwrap();
    let calls: Vec<_> = calls.lines().rev().take(2).collect();
    let add = add.strip_prefix("codex ").unwrap();
    assert_eq!(calls, ["mcp get bark --json", add]);

    // Nothing of it went to Claude Code.
    assert_eq!(
        (home.read(), home.calls()),
        (SETTINGS.into(), String::new())
    );
    // Which has a name too, and without one it is still meant.
    let named = home
        .works(&["claude"])
        .replace("`bark setup claude --", "`bark setup --");
    assert_eq!(named, home.works(&[]));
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
        "añil",
    ] {
        for args in [&[name][..], &[name, "--write"], &[name, "--remove"]] {
            let why = home.fails(args);
            assert!(
                why.starts_with("bark: no part of bark is for "),
                "{name:?}: {why}"
            );
            // Not "parts of bark": nobody has asked them yet.
            let has = ". Programs with such a name next to bark: `bark-";
            assert!(why.contains(has), "{name:?}: {why}");
            assert!(why.contains("`bark-claude`"), "{name:?}: {why}");
            assert!(!why.contains('\u{1b}'), "{why:?}");
            assert_eq!(why.lines().count(), 1, "{why:?}");
        }
    }
    // It is no path that somebody must know again: a letter that looks like another is written out.
    let why = home.fails(&["añil"]);
    assert!(
        why.starts_with(r"bark: no part of bark is for 'a\u{f1}il'. "),
        "{why}"
    );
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
    assert_eq!(fs::read_to_string(&notes).unwrap(), "--version\n".repeat(3));
    // The one that is a part of bark still works from there.
    let shown = said(run(&mut home.command(&program, &["claude"])));
    assert!(shown.contains("Nothing has changed yet"), "{shown}");

    // A file whose name has not the form of a part is not even asked that, though it lies there.
    write_program(&home.path("own/bark-Zebra"), &other);
    let ran = run(&mut home.command(&program, &["Zebra"]));
    assert_eq!(ran.status.code(), Some(1), "{ran:?}");
    let unknown = "bark: no part of bark is for Zebra. Programs with such a name next to bark: `bark-claude`, \
        `bark-zebra`";
    assert_eq!(why(ran), unknown);
    assert_eq!(fs::read_to_string(&notes).unwrap(), "--version\n".repeat(3));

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
    // And where nothing with such a name lies, there is nothing to list. On the disk of a Mac two of these names
    // are one file, so it may be gone with the first.
    for name in ["bark-zebra", "bark-Zebra", "bark-codex"] {
        let file = home.path("own").join(name);
        if file.exists() {
            fs::remove_file(file).unwrap();
        }
    }
    let ran = run(&mut home.command(&program, &["zebra"]));
    assert_eq!(ran.status.code(), Some(1), "{ran:?}");
    assert_eq!(
        why(ran),
        "bark: no part of bark is for zebra: no program with such a name lies next to bark"
    );
}
