//! `bark-codex setup`, against a folder and a `codex` of its own. Never against the real ones.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use bark_testkit::process::{run, write_program};
use tempfile::TempDir;

const PROGRAM: &str = env!("CARGO_BIN_EXE_bark-codex");

/// Keeps one server in `bark.json` as the real one prints it, and notes how it was called. `mcp add` replaces
/// what is there without a word, as the real one does.
const CODEX: &str = r#"#!/bin/sh
[ -n "$CODEX_HOME" ] || CODEX_HOME=$HOME/.codex
echo "$*" >> "$CODEX_HOME/calls"
kept=$CODEX_HOME/bark.json
case "$1 $2" in
"mcp get")
    [ -f "$kept" ] || { echo "Error: No MCP server named '$3' found." >&2; exit 1; }
    cat "$kept"
    ;;
"mcp add")
    shift 3
    env=null
    while [ "$1" != "--" ]; do
        env="{\"${2%%=*}\":\"${2#*=}\"}"
        shift 2
    done
    echo "{\"name\":\"bark\",\"enabled\":true,\"disabled_reason\":null,\"transport\":{\"type\":\"stdio\",
        \"command\":\"$2\",\"args\":[\"$3\"],\"env\":$env,\"env_vars\":[],\"cwd\":null},
        \"enabled_tools\":null,\"disabled_tools\":null,\"startup_timeout_sec\":null,
        \"tool_timeout_sec\":null}" > "$kept"
    echo "Added global MCP server 'bark'."
    ;;
"mcp remove")
    rm -f "$kept"
    echo "Removed global MCP server 'bark'."
    ;;
*) exit 2 ;;
esac
"#;

const GET: &str = "mcp get bark --json\n";

struct Home {
    root: TempDir,
}

impl Home {
    fn new() -> Self {
        let home = Self {
            root: tempfile::tempdir().unwrap(),
        };
        for folder in ["bin", ".codex", "other"] {
            fs::create_dir(home.path(folder)).unwrap();
        }
        write_program(&home.path("bin/codex"), CODEX);
        home
    }

    /// With this server `bark` in Codex already.
    fn with(transport: &str) -> Self {
        let home = Self::new();
        home.keep(transport, true);
        home
    }

    fn keep(&self, transport: &str, enabled: bool) {
        self.keep_with(
            transport,
            enabled,
            r#""enabled_tools":null,"startup_timeout_sec":null"#,
        );
    }

    /// With more of what Codex keeps for a server.
    fn keep_with(&self, transport: &str, enabled: bool, more: &str) {
        let server = format!(
            r#"{{"name":"bark","enabled":{enabled},"disabled_reason":null,"transport":{transport},{more}}}"#
        );
        fs::write(self.path(".codex/bark.json"), server).unwrap();
    }

    fn path(&self, name: &str) -> PathBuf {
        self.root.path().join(name)
    }

    /// The bark that it is told about. Nothing starts it here.
    fn bark(&self) -> String {
        self.path("bin/bark")
            .into_os_string()
            .into_string()
            .unwrap()
    }

    fn kept(&self) -> Option<String> {
        fs::read_to_string(self.path(".codex/bark.json")).ok()
    }

    /// How `codex` was called.
    fn calls(&self) -> String {
        fs::read_to_string(self.path(".codex/calls")).unwrap_or_default()
    }

    fn command(&self, args: &[&str]) -> Command {
        let path = format!("{}:/usr/bin:/bin", self.path("bin").display());
        let mut command = Command::new(PROGRAM);
        command
            .args(["--bark", &self.bark(), "setup"])
            .args(args)
            .env("PATH", path)
            .env("HOME", self.root.path())
            .env_remove("CODEX_HOME");
        command
    }

    fn works(&self, args: &[&str]) -> String {
        said(&run(&mut self.command(args)))
    }

    /// What it says about why it did not work.
    fn fails(&self, args: &[&str]) -> String {
        why(&run(&mut self.command(args)))
    }
}

fn said(ran: &Output) -> String {
    assert!(ran.status.success(), "{ran:?}");
    String::from_utf8(ran.stdout.clone()).unwrap()
}

fn why(ran: &Output) -> String {
    assert_eq!(ran.status.code(), Some(1), "{ran:?}");
    assert!(ran.stdout.is_empty(), "{ran:?}");
    String::from_utf8(ran.stderr.clone()).unwrap()
}

/// As `codex mcp list --json` prints the part of a server that a program starts.
fn stdio(command: &str, args: &str, env: &str) -> String {
    format!(
        r#"{{"type":"stdio","command":"{command}","args":{args},"env":{env},"env_vars":[],"cwd":null}}"#
    )
}

const ALL: [&[&str]; 3] = [&[], &["--write"], &["--remove"]];

#[test]
fn it_shows_what_it_would_add_and_changes_nothing() {
    let home = Home::new();
    let shown = home.works(&[]);
    for part in [
        &format!("codex mcp add bark -- {} mcp", home.bark()),
        &home.path(".codex/config.toml").display().to_string(),
        "Nothing has changed yet",
        "--write",
        "--remove",
    ] {
        assert!(shown.contains(part), "{part}: {shown}");
    }
    assert_eq!(home.calls(), GET);
    assert_eq!(home.kept(), None);
}

#[test]
fn it_adds_its_server_and_takes_it_out_again() {
    let home = Home::new();
    let done = home.works(&["--write"]);
    assert!(done.contains("bark is in Codex now"), "{done}");
    // Nobody is promised a wake-up that does not exist yet.
    assert!(done.contains("cannot wake"), "{done}");
    let add = format!("mcp add bark -- {} mcp\n", home.bark());
    assert_eq!(home.calls(), format!("{GET}{add}{GET}"));
    let kept = home.kept().unwrap();
    assert!(
        kept.contains(&format!("\"command\":\"{}\"", home.bark())),
        "{kept}"
    );

    let gone = home.works(&["--remove"]);
    assert!(gone.contains("no longer in Codex"), "{gone}");
    assert_eq!(home.kept(), None);
    let calls = format!("{GET}{add}{GET}{GET}mcp remove bark\n{GET}");
    assert_eq!(home.calls(), calls);

    let left = home.works(&["--remove"]);
    assert!(left.contains("is not in Codex"), "{left}");
    assert_eq!(home.calls(), format!("{calls}{GET}"));
}

#[test]
fn the_second_time_changes_nothing() {
    let home = Home::new();
    home.works(&["--write"]);
    let (kept, calls) = (home.kept(), home.calls());
    for args in [&["--write"][..], &[]] {
        let again = home.works(args);
        assert!(again.contains("already in Codex"), "{again}");
    }
    assert_eq!(home.kept(), kept);
    assert_eq!(home.calls(), format!("{calls}{GET}{GET}"));
}

/// Codex gives a server none of its own variables. Whoever keeps Codex somewhere else needs that place in
/// the entry, or bark could not reach that Codex later.
#[test]
fn a_codex_that_is_kept_elsewhere_is_named_in_the_entry() {
    let home = Home::new();
    let elsewhere = home.path("other").into_os_string().into_string().unwrap();
    let at = |args: &[&str]| {
        let mut command = home.command(args);
        said(&run(command.env("CODEX_HOME", &elsewhere)))
    };
    let add = format!(
        "mcp add bark --env CODEX_HOME={elsewhere} -- {} mcp",
        home.bark()
    );
    let shown = at(&[]);
    assert!(shown.contains(&format!("codex {add}")), "{shown}");
    assert!(
        shown.contains(&format!("{elsewhere}/config.toml")),
        "{shown}"
    );
    at(&["--write"]);
    let calls = fs::read_to_string(home.path("other/calls")).unwrap();
    assert_eq!(calls, format!("{GET}{GET}{add}\n{GET}"));
    let again = at(&["--write"]);
    assert!(again.contains("already in Codex"), "{again}");
    // The place in the entry is bark's own, not a variable that somebody gave it.
    let gone = at(&["--remove"]);
    assert!(gone.contains("no longer in Codex"), "{gone}");
    assert!(!home.path("other/bark.json").exists());
    // Nothing went to the usual place.
    assert_eq!(home.calls(), "");
}

/// An entry with a place is wrong for a Codex that is kept in the usual one, and the other way round.
#[test]
fn an_entry_that_names_another_place_of_codex_is_written_again() {
    let home = Home::new();
    let elsewhere = r#"{"CODEX_HOME":"/somewhere/else"}"#;
    home.keep(&stdio(&home.bark(), r#"["mcp"]"#, elsewhere), true);
    let shown = home.works(&[]);
    assert!(shown.contains("Nothing has changed yet"), "{shown}");
    home.works(&["--write"]);
    let kept = home.kept().unwrap();
    assert!(kept.contains("\"env\":null"), "{kept}");
}

#[test]
fn a_bark_from_another_place_is_replaced_and_it_says_so() {
    let home = Home::with(&stdio("/old/place/bark", r#"["mcp"]"#, "null"));
    let shown = home.works(&[]);
    assert!(shown.contains("/old/place/bark"), "{shown}");
    assert!(shown.contains("replace"), "{shown}");
    assert!(home.kept().unwrap().contains("/old/place/bark"));
    let done = home.works(&["--write"]);
    assert!(done.contains("bark is in Codex now"), "{done}");
    assert!(home.kept().unwrap().contains(&home.bark()));
    assert!(!home.calls().contains("remove"), "{}", home.calls());
}

/// `codex mcp add` drops all of them, as tried with Codex 0.180.0. Such as `env_vars`, which bark 0.2.0 needed.
#[test]
fn what_somebody_set_for_the_entry_is_not_lost() {
    let plain = r#""enabled_tools":null,"disabled_tools":null,"startup_timeout_sec":null,"tool_timeout_sec":null"#;
    let old = |more: &str| {
        format!(r#"{{"type":"stdio","command":"/old/place/bark","args":["mcp"],{more}}}"#)
    };
    let set = [
        (
            "env",
            old(r#""env":{"BARK_DATA_DIR":"/data"},"env_vars":[],"cwd":null"#),
            plain,
            true,
        ),
        (
            "env_vars",
            old(r#""env":null,"env_vars":["XDG_RUNTIME_DIR"],"cwd":null"#),
            plain,
            true,
        ),
        (
            "cwd",
            old(r#""env":null,"env_vars":[],"cwd":"/tmp""#),
            plain,
            true,
        ),
        (
            "enabled_tools",
            old(r#""env":null"#),
            r#""enabled_tools":["who"]"#,
            true,
        ),
        (
            "disabled_tools",
            old(r#""env":null"#),
            r#""disabled_tools":["send"]"#,
            true,
        ),
        (
            "startup_timeout_sec",
            old(r#""env":null"#),
            r#""startup_timeout_sec":30.0"#,
            true,
        ),
        (
            "tool_timeout_sec",
            old(r#""env":null"#),
            r#""tool_timeout_sec":60.0"#,
            true,
        ),
        ("enabled", old(r#""env":null"#), plain, false),
        // Something that a later Codex keeps.
        ("retries", old(r#""env":null"#), r#""retries":3"#, true),
    ];
    for (name, transport, more, enabled) in set {
        let home = Home::new();
        home.keep_with(&transport, enabled, more);
        let before = home.kept();
        let shown = home.works(&[]);
        for part in [
            &format!("`{name}`"),
            "/old/place/bark",
            "left alone",
            "--remove",
        ] {
            assert!(shown.contains(part), "{name}, {part}: {shown}");
        }
        let why = home.fails(&["--write"]);
        assert!(why.contains(&format!("`{name}`")), "{name}: {why}");
        assert!(why.contains("nothing changed"), "{name}: {why}");
        assert_eq!(home.kept(), before, "{name}");
        assert!(!home.calls().contains("add"), "{name}: {}", home.calls());
        home.works(&["--remove"]);
        assert_eq!(home.kept(), None, "{name}");
    }
}

/// It starts this bark already, so there is nothing to write and nothing to lose.
#[test]
fn an_entry_of_this_bark_keeps_its_variables() {
    let home = Home::new();
    home.keep(
        &stdio(&home.bark(), r#"["mcp"]"#, r#"{"BARK_DATA_DIR":"/data"}"#),
        true,
    );
    let before = home.kept();
    for args in [&[][..], &["--write"]] {
        let shown = home.works(args);
        assert!(shown.contains("already in Codex"), "{shown}");
    }
    assert_eq!(home.kept(), before);
    assert_eq!(home.calls(), GET.repeat(2));
}

#[test]
fn another_server_with_the_name_is_left_alone() {
    let web = r#"{"type":"streamable_http","url":"https://example.invalid/mcp","bearer_token_env_var":null}"#;
    for transport in [
        stdio("/usr/bin/barker", r#"["mcp"]"#, "null"),
        stdio("/usr/bin/bark", r#"["mcp","--more"]"#, "null"),
        stdio("/usr/bin/bark", "[]", "null"),
        web.into(),
    ] {
        let home = Home::with(&transport);
        let before = home.kept();
        for args in ALL {
            let why = home.fails(args);
            assert!(
                why.contains("another server with the name bark"),
                "{transport}: {why}"
            );
            assert!(why.contains("nothing changed"), "{why}");
        }
        assert_eq!(home.kept(), before);
        assert_eq!(home.calls(), GET.repeat(3), "{transport}");
    }
}

#[test]
fn a_server_that_is_turned_off_is_not_called_ready() {
    let home = Home::new();
    home.keep(&stdio(&home.bark(), r#"["mcp"]"#, "null"), false);
    for args in [&[][..], &["--write"]] {
        let shown = home.works(args);
        assert!(shown.contains("turned off"), "{shown}");
        assert!(shown.contains("enabled"), "{shown}");
    }
    assert_eq!(home.calls(), GET.repeat(2));
}

#[test]
fn what_it_does_not_understand_is_left_alone() {
    for odd in [
        "",
        "{",
        "[]",
        r#"{"name":"bark"}"#,
        r#"{"name":"bark","enabled":"yes","transport":{"type":"stdio","command":"/x/bark","args":["mcp"]}}"#,
        r#"{"name":"bark","enabled":true,"transport":"stdio"}"#,
        r#"{"name":"bark","enabled":true,"transport":{"type":"stdio","command":7,"args":["mcp"]}}"#,
        r#"{"name":"bark","enabled":true,"transport":{"type":"stdio","command":"/x/bark","args":"mcp"}}"#,
        r#"{"name":"bark","enabled":true,"transport":{"type":"stdio","command":"/x/bark","args":["mcp"],"env":[]}}"#,
        r#"{"name":"bark","enabled":true,"transport":{"type":"stdio","command":"/x/bark","args":["mcp"],"env":{"CODEX_HOME":1}}}"#,
    ] {
        let home = Home::new();
        let text =
            format!("#!/bin/sh\necho \"$*\" >> \"$HOME/.codex/calls\"\ncat <<'END'\n{odd}\nEND\n");
        write_program(&home.path("bin/codex"), &text);
        for args in ALL {
            let why = home.fails(args);
            assert!(why.contains("codex mcp get bark --json"), "{odd}: {why}");
            assert!(why.contains("nothing changed"), "{odd}: {why}");
        }
        assert_eq!(home.calls(), GET.repeat(3), "{odd}");
    }
}

/// Such as a configuration that Codex cannot read. That is not the same as "bark is not there".
#[test]
fn a_codex_that_fails_is_not_taken_for_one_without_bark() {
    let home = Home::new();
    let text = "#!/bin/sh\necho 'Error: failed to load bootstrap configuration' >&2\nexit 1\n";
    write_program(&home.path("bin/codex"), text);
    for args in ALL {
        let why = home.fails(args);
        assert!(why.contains("`codex mcp get bark --json` failed"), "{why}");
        assert!(
            why.contains("failed to load bootstrap configuration"),
            "{why}"
        );
    }
}

#[test]
fn it_says_when_codex_did_not_do_what_it_was_asked() {
    let missing = "{ echo \"Error: No MCP server named 'bark' found.\" >&2; exit 1; }";
    // It says what it has, and yes to everything else.
    let deaf = |has: &str| format!("#!/bin/sh\n[ \"$2\" != get ] || {has}\n");
    let home = Home::new();
    write_program(&home.path("bin/codex"), &deaf(missing));
    let why = home.fails(&["--write"]);
    assert!(why.contains("is still not in Codex"), "{why}");

    let ours = format!(
        r#"{{"name":"bark","enabled":true,"transport":{}}}"#,
        stdio(&home.bark(), r#"["mcp"]"#, "null")
    );
    write_program(&home.path("bin/codex"), &deaf(&format!("echo '{ours}'")));
    let why = home.fails(&["--remove"]);
    assert!(why.contains("is still in Codex"), "{why}");

    let refuses =
        format!("#!/bin/sh\n[ \"$2\" != get ] || {missing}\necho 'no room' >&2\nexit 3\n");
    write_program(&home.path("bin/codex"), &refuses);
    let why = home.fails(&["--write"]);
    assert!(why.contains("`codex mcp add bark -- "), "{why}");
    assert!(why.contains("no room"), "{why}");
}

/// The entry is read by a server whose folder is another one.
#[test]
fn a_place_of_codex_that_is_no_full_path_is_refused() {
    let home = Home::new();
    for args in ALL {
        let mut command = home.command(args);
        let why = why(&run(command
            .env("CODEX_HOME", "other")
            .current_dir(home.root.path())));
        assert!(why.contains("CODEX_HOME"), "{why}");
        assert!(why.contains("nothing changed"), "{why}");
    }
    assert!(!home.path("other/calls").exists());
}

#[test]
fn without_codex_it_says_that_codex_is_missing() {
    let home = Home::new();
    fs::remove_file(home.path("bin/codex")).unwrap();
    for args in ALL {
        let why = home.fails(args);
        assert!(why.contains("`codex`"), "{why}");
        assert!(why.contains("PATH"), "{why}");
    }
}

/// It would not know its own entry again.
#[test]
fn a_bark_with_another_name_is_refused() {
    let home = Home::new();
    for args in ALL {
        let mut command = Command::new(PROGRAM);
        command
            .args(["--bark", "/usr/bin/barker", "setup"])
            .args(args);
        command.env("HOME", home.root.path());
        command.env(
            "PATH",
            format!("{}:/usr/bin:/bin", home.path("bin").display()),
        );
        let why = why(&run(&mut command));
        assert!(why.contains("must have the name `bark`"), "{why}");
    }
    assert_eq!(home.calls(), "");
}

/// Until `bark setup` starts it, somebody runs it by hand, and it lies next to bark.
#[test]
fn without_a_bark_it_takes_the_one_next_to_it() {
    let home = Home::new();
    let own = home.path("bin/bark-codex");
    bark_testkit::process::copy_program(Path::new(PROGRAM), &own);
    let mut alone = Command::new(&own);
    alone.arg("setup").env("HOME", home.root.path());
    alone.env(
        "PATH",
        format!("{}:/usr/bin:/bin", home.path("bin").display()),
    );
    let why = why(&run(&mut alone));
    assert!(why.contains(&home.bark()), "{why}");
    assert!(why.contains("--bark"), "{why}");

    write_program(&home.path("bin/bark"), "#!/bin/sh\n");
    let shown = said(&run(&mut alone));
    assert!(
        shown.contains(&format!("codex mcp add bark -- {} mcp", home.bark())),
        "{shown}"
    );
}

#[test]
fn it_says_which_version_it_is() {
    let ran = run(Command::new(PROGRAM).arg("--version"));
    let version = said(&ran);
    let expected = format!("bark-codex {}", env!("CARGO_PKG_VERSION"));
    assert!(version.starts_with(&expected), "{version}");
}

#[test]
fn without_a_command_it_shows_what_it_has() {
    let ran = run(&mut Command::new(PROGRAM));
    let help = String::from_utf8(ran.stderr).unwrap();
    assert!(help.contains("setup"), "{help}");
    assert!(help.contains("--bark"), "{help}");
    // Not 2: what starts it may take that for something else, as Claude Code does with a hook.
    assert_eq!(ran.status.code(), Some(1));
}
