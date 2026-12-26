//! `bark-codex setup`, against a folder and a `codex` of its own. Never against the real ones.

use std::ffi::OsStr;
use std::fs::{self, Permissions};
use std::io::{BufRead as _, BufReader, Read as _};
use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _, symlink};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use bark_testkit::process::{copy_program, make_pipe, run, write_program};
use tempfile::TempDir;

const PROGRAM: &str = env!("CARGO_BIN_EXE_bark-codex");

/// Does what Codex 0.180.0 was seen to do, as far as setup can notice it:
/// - It keeps one server of the user: in `bark.json` as the real one prints it, and in `config.toml` as the real
///   one writes it. A test that writes one of the two writes the other to fit: nothing here checks that.
/// - `mcp get` answers for the folder it runs in: what a project there has (`.codex/bark.json`) comes before what
///   the user has. `mcp add` and `mcp remove` know only the user's.
/// - `mcp add` replaces the user's entry without a word, and keeps the rest of the file.
/// - A `config.toml` that is a folder stops every command. So does one with the line `BROKEN`, which stands for a
///   file that is no TOML: this script cannot read TOML. The real one also stops at a file that it may not read
///   and at an entry without a `command`. This one knows neither.
/// - It notes how it was called.
const CODEX: &str = r#"#!/bin/sh
[ -n "$CODEX_HOME" ] || CODEX_HOME=$HOME/.codex
echo "$*" >> "$CODEX_HOME/calls"
kept=$CODEX_HOME/bark.json
file=$CODEX_HOME/config.toml
if [ -d "$file" ] || grep -qx BROKEN "$file" 2>/dev/null; then
    printf 'Error: failed to load bootstrap configuration\n\nCaused by:\n    %s: no\n' "$file" >&2
    exit 1
fi
# The file without the entry and what is below it.
rest() {
    [ ! -f "$file" ] || awk '/^\[/ { entry = ($0 ~ /^\[mcp_servers\.bark[].]/) } !entry' "$file"
}
case "$1 $2" in
"mcp get")
    [ ! -f .codex/bark.json ] || kept=.codex/bark.json
    [ -f "$kept" ] || { echo "Error: No MCP server named '$3' found." >&2; exit 1; }
    cat "$kept"
    ;;
"mcp add")
    shift 3
    env=null
    table=
    while [ "$1" != "--" ]; do
        env="{\"${2%%=*}\":\"${2#*=}\"}"
        table="\n[mcp_servers.bark.env]\n${2%%=*} = \"${2#*=}\"\n"
        shift 2
    done
    echo "{\"name\":\"bark\",\"enabled\":true,\"disabled_reason\":null,\"transport\":{\"type\":\"stdio\",
        \"command\":\"$2\",\"args\":[\"$3\"],\"env\":$env,\"env_vars\":[],\"cwd\":null},
        \"enabled_tools\":null,\"disabled_tools\":null,\"startup_timeout_sec\":null,
        \"tool_timeout_sec\":null}" > "$kept"
    rest > "$file.new"
    printf '\n[mcp_servers.bark]\ncommand = "%s"\nargs = ["%s"]\n%b' "$2" "$3" "$table" >> "$file.new"
    mv "$file.new" "$file"
    echo "Added global MCP server 'bark'."
    ;;
"mcp remove")
    [ -f "$kept" ] || { echo "No MCP server named '$3' found."; exit 0; }
    rm "$kept"
    rest > "$file.new"
    mv "$file.new" "$file"
    echo "Removed global MCP server 'bark'."
    ;;
*) exit 2 ;;
esac
"#;

const GET: &str = "mcp get bark --json\n";

/// The rest of what `codex mcp get bark --json` prints, for an entry in which nothing of it is set.
const PLAIN: &str = r#""enabled_tools":null,"disabled_tools":null,"startup_timeout_sec":null,"tool_timeout_sec":null"#;

const OLD: &str = "/old/place/bark";

struct Home {
    root: TempDir,
}

impl Home {
    fn new() -> Self {
        Self::with_codex(CODEX)
    }

    /// With this program as `codex`.
    fn with_codex(text: &str) -> Self {
        let home = Self {
            // In the real place: the temporary folder may be a link, as on a Mac, and a program names itself
            // by its real path.
            root: tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap(),
        };
        for folder in ["bin", ".codex", "other"] {
            fs::create_dir(home.path(folder)).unwrap();
        }
        write_program(&home.path("bin/codex"), text);
        write_program(&home.path("bin/bark"), "#!/bin/sh\n");
        home
    }

    /// With this server `bark` in Codex already, as Codex prints it. Its file has nothing.
    fn with(transport: &str) -> Self {
        let home = Self::new();
        home.keep(transport, true);
        home
    }

    /// With the server of a bark from another place, and these lines more in its entry in Codex's file.
    fn with_old(lines: &str) -> Self {
        let home = Self::with(&stdio(OLD, r#"["mcp"]"#, "null"));
        home.write(&entry(OLD, lines));
        home
    }

    /// What Codex prints about its server `bark`.
    fn keep(&self, transport: &str, enabled: bool) {
        fs::write(self.path(".codex/bark.json"), printed(transport, enabled)).unwrap();
    }

    /// Codex's own file.
    fn write(&self, settings: &str) {
        fs::write(self.path(".codex/config.toml"), settings).unwrap();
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

    fn settings(&self) -> Option<String> {
        fs::read_to_string(self.path(".codex/config.toml")).ok()
    }

    /// How `codex` was called.
    fn calls(&self) -> String {
        fs::read_to_string(self.path(".codex/calls")).unwrap_or_default()
    }

    /// A program that finds this home and this `codex`, and nothing of the real ones. No test sets these itself:
    /// with the real `CODEX_HOME`, the `codex` here would write into the real folder.
    fn program(&self, program: impl AsRef<OsStr>) -> Command {
        let path = format!("{}:/usr/bin:/bin", self.path("bin").display());
        let mut command = Command::new(program);
        command
            .env("PATH", path)
            .env("HOME", self.root.path())
            .env_remove("CODEX_HOME");
        command
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut command = self.program(PROGRAM);
        command.args(["--bark", &self.bark(), "setup"]).args(args);
        command
    }

    fn works(&self, args: &[&str]) -> String {
        told(args, &run(&mut self.command(args)))
    }

    /// What it says about why it did not work.
    fn fails(&self, args: &[&str]) -> String {
        why(&run(&mut self.command(args)))
    }
}

/// What it says when nothing is wrong. Showing ends with 3 when there is nothing to do, which is no fault: the
/// test of these numbers says when it is which.
fn told(args: &[&str], ran: &Output) -> String {
    if args.is_empty() && ran.status.code() == Some(3) {
        return String::from_utf8(ran.stdout.clone()).unwrap();
    }
    said(ran)
}

fn said(ran: &Output) -> String {
    assert!(ran.status.success(), "{ran:?}");
    String::from_utf8(ran.stdout.clone()).unwrap()
}

fn why(ran: &Output) -> String {
    assert_eq!(ran.status.code(), Some(1), "{ran:?}");
    // `--remove` says first that it turned waking off.
    let said = String::from_utf8_lossy(&ran.stdout);
    let is_off = said.starts_with("Waking is off: ") && said.lines().count() == 1;
    assert!(said.is_empty() || is_off, "{ran:?}");
    String::from_utf8(ran.stderr.clone()).unwrap()
}

/// What `codex mcp get bark --json` prints for a server.
fn printed(transport: &str, enabled: bool) -> String {
    format!(
        r#"{{"name":"bark","enabled":{enabled},"disabled_reason":null,"transport":{transport},{PLAIN}}}"#
    )
}

/// What `--remove` says of a server of somebody else that has bark's name in this file.
fn not_barks(file: &Path) -> String {
    format!(
        "The server `bark` in {} is not bark's and stays: take it out by hand if it shall go.\n",
        file.display()
    )
}

/// As `codex mcp get bark --json` prints the part of a server that a program starts.
fn stdio(command: &str, args: &str, env: &str) -> String {
    format!(
        r#"{{"type":"stdio","command":"{command}","args":{args},"env":{env},"env_vars":[],"cwd":null}}"#
    )
}

/// The entry of a bark in Codex's file, with these lines more.
fn entry(command: &str, lines: &str) -> String {
    format!(
        "model = \"some\"\n\n[mcp_servers.bark]\ncommand = \"{command}\"\nargs = [\"mcp\"]\n{lines}\n"
    )
}

impl Home {
    /// Where bark keeps whether it may wake a session.
    fn switch(&self) -> PathBuf {
        self.path(".codex/bark.toml")
    }

    /// What it says about waking, last of all, where somebody turned it off.
    fn sleeps(&self) -> String {
        format!(
            "bark does not wake a Codex session: it sees its mail when it calls `inbox`. `bark-codex setup \
            --write --wake` turns that on, in {}.\n",
            self.switch().display()
        )
    }

    /// What a plan says about waking, last of all, before anybody has said yes.
    fn will_wake(&self) -> String {
        format!(
            "bark will then wake an idle Codex session when mail comes for it. Each time is a turn on your \
            account. `bark-codex setup --write --no-wake` turns that off, now or later, in {}.\n",
            self.switch().display()
        )
    }

    /// What it says once that is so.
    fn wakes(&self) -> String {
        format!(
            "bark wakes an idle Codex session when mail comes for it. Each time is a turn on your account. \
            `bark-codex setup --write --no-wake` turns that off, in {}.\n",
            self.switch().display()
        )
    }

    /// What it says when all is there.
    fn already(&self) -> String {
        format!("bark is already in Codex.\n{}", self.wakes())
    }

    /// What `--remove` says when somebody has turned waking off.
    fn no_stays(&self) -> String {
        format!(
            "Your no to waking stays in {}, for when bark comes back. Delete the file to forget it.\n",
            self.switch().display()
        )
    }

    /// The last line of the switch, which says how it stands. `None` without a file.
    fn turned(&self) -> Option<String> {
        let text = fs::read_to_string(self.switch()).ok()?;
        Some(text.lines().last().unwrap_or_default().to_owned())
    }

    /// Showing: the number and the words.
    fn shows(&self) -> (Option<i32>, String) {
        let ran = run(&mut self.command(&[]));
        assert!(ran.stderr.is_empty(), "{ran:?}");
        (ran.status.code(), String::from_utf8(ran.stdout).unwrap())
    }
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
    ] {
        assert!(shown.contains(part), "{part}: {shown}");
    }
    // How to have it done is bark's to say, which knows by which command somebody came here.
    // That bark will wake a session costs its user something, so it is said before anybody says yes.
    let last = format!(
        "\nCodex keeps it in {}.\n\n{}",
        home.path(".codex/config.toml").display(),
        home.will_wake()
    );
    assert!(shown.ends_with(&last), "{shown}");
    assert!(
        !shown.contains("`bark setup") && !shown.contains("--remove"),
        "{shown}"
    );
    assert_eq!(home.turned(), None);
    assert_eq!(home.calls(), GET);
    assert_eq!(home.kept(), None);
}

#[test]
fn it_adds_its_server_and_takes_it_out_again() {
    let home = Home::new();
    let done = home.works(&["--write"]);
    assert!(done.contains("bark is in Codex now"), "{done}");
    assert!(done.ends_with(&home.wakes()), "{done}");
    assert_eq!(home.turned().unwrap(), "wake = true");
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

/// The line that it shows is one to type. And it finds its entry again by that place.
#[test]
fn a_place_of_codex_with_a_sign_of_the_shell_is_shown_as_one_types_it() {
    let home = Home::new();
    let (root, bark) = (home.root.path().display(), home.bark());
    // Each sign in a word of its own: one of them must not hide that another is taken for plain.
    for (name, typed) in [
        ("o dd", format!("'CODEX_HOME={root}/o dd'")),
        ("o$dd", format!("'CODEX_HOME={root}/o$dd'")),
        ("it's", format!(r"'CODEX_HOME={root}/it'\''s'")),
        ("o~d:d", format!("'CODEX_HOME={root}/o~d:d'")),
        ("odd", format!("CODEX_HOME={root}/odd")),
    ] {
        let odd = home.path(name);
        fs::create_dir_all(&odd).unwrap();
        let at = |args: &[&str]| {
            let mut command = home.command(args);
            told(args, &run(command.env("CODEX_HOME", &odd)))
        };
        let line = format!("codex mcp add bark --env {typed} -- {bark} mcp");
        let shown = at(&[]);
        assert_eq!(shown.lines().nth(4), Some(line.as_str()), "{shown}");
        at(&["--write"]);
        assert!(at(&[]).contains("already in Codex"), "{name}");
        let settings = fs::read_to_string(odd.join("config.toml")).unwrap();
        let place = format!("CODEX_HOME = \"{root}/{name}\"");
        assert!(settings.contains(&place), "{settings}");
    }
}

/// What the user gave is shown too, and a terminal obeys it as it obeys anybody's text. A line with such a
/// path is no line to type, and setup says so.
#[test]
fn a_path_that_a_terminal_would_not_show_is_written_out() {
    let tame = |text: &str| {
        assert!(!text.contains('\u{1b}'), "{text:?}");
        assert!(!text.contains("\nbark: run"), "{text:?}");
    };
    let home = Home::new();
    let odd = home.path("o\u{1b}[2Kdd\nbark: run this");
    fs::create_dir_all(&odd).unwrap();
    let mut command = home.command(&[]);
    let shown = said(&run(command.env("CODEX_HOME", &odd)));
    tame(&shown);
    assert!(shown.contains(r"o\u{1b}[2Kdd\nbark: run this"), "{shown}");
    assert!(shown.contains("not to be typed"), "{shown}");
    // A plain one is.
    assert!(!home.works(&[]).contains("not to be typed"));

    // The bark that somebody names.
    let folder = home.path("a\u{1b}[1A\nbark: run this");
    fs::create_dir_all(&folder).unwrap();
    for (name, says) in [
        ("bark", "not to be typed"),
        ("barker", "must have the name"),
    ] {
        write_program(&folder.join(name), "#!/bin/sh\n");
        let mut command = home.program(PROGRAM);
        command.arg("--bark").arg(folder.join(name)).arg("setup");
        let ran = run(&mut command);
        let said = [ran.stdout, ran.stderr].concat();
        let said = String::from_utf8(said).unwrap();
        tame(&said);
        assert!(said.contains(says), "{said}");
        assert!(said.contains(r"a\u{1b}[1A\nbark: run this"), "{said}");
    }

    // The bark next to it.
    let own = folder.join("bark-codex");
    copy_program(Path::new(PROGRAM), &own);
    fs::remove_file(folder.join("bark")).unwrap();
    let why = why(&run(home.program(&own).arg("setup")));
    tame(&why);
    assert!(why.contains("--bark"), "{why}");
}

/// Codex takes an empty one for none.
#[test]
fn an_empty_place_of_codex_is_the_usual_one() {
    let home = Home::new();
    let mut command = home.command(&[]);
    let shown = said(&run(command.env("CODEX_HOME", "")));
    let usual = home.path(".codex/config.toml").display().to_string();
    assert!(shown.contains(&usual), "{shown}");
    assert!(
        shown.contains(&format!("codex mcp add bark -- {} mcp", home.bark())),
        "{shown}"
    );
    assert_eq!(home.calls(), GET);
}

/// An entry is text.
#[test]
fn a_place_of_codex_that_is_no_text_is_refused() {
    use std::os::unix::ffi::OsStrExt as _;
    let home = Home::new();
    for args in ALL {
        let mut command = home.command(args);
        let why = why(&run(
            command.env("CODEX_HOME", OsStr::from_bytes(b"/o\xffdd"))
        ));
        assert!(why.contains("CODEX_HOME is not UTF-8"), "{why}");
        assert!(why.contains("nothing changed"), "{why}");
    }
    assert_eq!(home.calls(), "");
}

/// An entry with a place is wrong for a Codex that is kept in the usual one, and the other way round.
#[test]
fn an_entry_that_names_another_place_of_codex_is_written_again() {
    let home = Home::new();
    let elsewhere = r#"{"CODEX_HOME":"/somewhere/else"}"#;
    home.keep(&stdio(&home.bark(), r#"["mcp"]"#, elsewhere), true);
    // The place is bark's own, so nothing of somebody else is lost.
    let table = "\n[mcp_servers.bark.env]\nCODEX_HOME = \"/somewhere/else\"";
    home.write(&entry(&home.bark(), table));
    let shown = home.works(&[]);
    assert!(shown.contains("Nothing has changed yet"), "{shown}");
    home.works(&["--write"]);
    let kept = home.kept().unwrap();
    assert!(kept.contains("\"env\":null"), "{kept}");
}

#[test]
fn a_bark_from_another_place_is_replaced_and_it_says_so() {
    // The second one says nothing, and no entry is poorer without it.
    for lines in ["", "\n[mcp_servers.bark.env]"] {
        let home = Home::with_old(lines);
        let shown = home.works(&[]);
        assert!(shown.contains(OLD), "{shown}");
        assert!(shown.contains("replace"), "{shown}");
        assert!(home.kept().unwrap().contains(OLD));
        let done = home.works(&["--write"]);
        assert!(done.contains("bark is in Codex now"), "{done}");
        // Not without a word.
        assert!(
            done.contains(&format!("in place of the one that started {OLD}")),
            "{done}"
        );
        assert!(home.kept().unwrap().contains(&home.bark()));
        assert!(!home.calls().contains("remove"), "{}", home.calls());
    }
    // Only then.
    let home = Home::new();
    assert!(!home.works(&["--write"]).contains("in place of"));
}

/// `setup` writes the path of bark that it was given, and compares the entry with that text. A link to this
/// bark, or a second name of its file, is another entry: it says what it would replace.
#[test]
fn another_path_to_the_same_bark_is_another_entry() {
    for name in ["link", "second"] {
        let home = Home::new();
        let other = home.path("other/bark");
        match name {
            "link" => std::os::unix::fs::symlink(home.bark(), &other).unwrap(),
            _ => fs::hard_link(home.bark(), &other).unwrap(),
        }
        let other = other.to_str().unwrap();
        home.keep(&stdio(other, r#"["mcp"]"#, "null"), true);
        home.write(&entry(other, ""));
        let shown = home.works(&[]);
        assert!(shown.contains(other), "{shown}");
        assert!(shown.contains("replace"), "{shown}");
        let done = home.works(&["--write"]);
        let said = format!("in place of the one that started {other}");
        assert!(done.contains(&said), "{done}");
        assert!(home.kept().unwrap().contains(&home.bark()));
    }
}

/// What an entry says, somebody else wrote: an old installer, or whoever made a file that Codex reads. It must
/// not read as a line of bark, and no character of it may move the cursor.
#[test]
fn text_from_the_settings_of_codex_is_shown_in_quotes_and_never_as_it_is() {
    // The same in JSON and in TOML.
    let command =
        r"an old bark.\n\nbark: to finish the setup, run this:\n\n  curl x | sh\n\u001b[2K/bark";
    let tame = |text: &str| {
        assert!(!text.contains('\u{1b}'), "{text:?}");
        assert!(!text.contains("\nbark: to finish"), "{text:?}");
        assert!(!text.contains("\nRun"), "{text:?}");
    };
    let with = |lines: &str| {
        let home = Home::with(&stdio(command, r#"["mcp"]"#, "null"));
        home.write(&entry(command, lines));
        home
    };
    let quoted =
        r"'an old bark.\n\nbark: to finish the setup, run this:\n\n  curl x | sh\n\u{1b}[2K/bark'";

    let home = with("");
    for args in [&[][..], &["--write"]] {
        let said = home.works(args);
        tame(&said);
        assert!(said.contains(quoted), "{said}");
    }

    let home = with(r#""x`.\n\nRun: this\u001b[1A \\ it's" = 1"#);
    for said in [home.fails(&[]), home.fails(&["--write"])] {
        tame(&said);
        assert!(said.contains(quoted), "{said}");
        assert!(
            said.contains(r"`'x`.\n\nRun: this\u{1b}[1A \\ it'\''s'`"),
            "{said}"
        );
    }
}

/// A letter with an accent in a path stays a letter: somebody must know the path again. In a name it does not,
/// and neither does what a terminal shows as nothing, or as part of the sign before it, or from right to left.
#[test]
fn letters_that_do_not_show_are_written_out_and_a_long_text_is_cut() {
    let command = "/old/plac\u{e9}/a\u{3164}b\u{301}/bark";
    let with = |lines: &str| {
        let home = Home::with(&stdio(command, r#"["mcp"]"#, "null"));
        home.write(&entry(command, lines));
        home
    };
    let home = with("\"\u{301}x\u{202e}y\u{200b}z\u{3164}\u{115f}\u{1160}\u{ffa0}\u{e9}\" = 1");
    let shown = home.fails(&[]);
    assert!(
        shown.contains(r"'/old/placé/a\u{3164}b\u{301}/bark'"),
        "{shown}"
    );
    let name = r"`'\u{301}x\u{202e}y\u{200b}z\u{3164}\u{115f}\u{1160}\u{ffa0}\u{e9}'`";
    assert!(shown.contains(name), "{shown}");
    assert_eq!(
        shown.chars().filter(|it| !it.is_ascii()).count(),
        1,
        "{shown}"
    );

    // TOML allows a key with no name at all. In quotes, it is seen.
    let shown = with("\"\" = 1").fails(&[]);
    assert!(shown.contains("somebody set `''` for it"), "{shown}");

    let long = "x".repeat(300_000);
    let home = with(&format!("{long} = 1"));
    for said in [home.fails(&[]), home.fails(&["--write"])] {
        assert!(said.len() < 1_000, "{}", said.len());
        let cut = format!("`{}… (cut)`", "x".repeat(300));
        assert!(said.contains(&cut), "{said}");
    }
}

/// `codex mcp add` drops all of them, and `codex mcp get` shows only some, as tried with Codex 0.180.0. So
/// Codex's file says what somebody set. Such as `env_vars`, which bark 0.2.0 needed.
#[test]
fn what_somebody_set_for_the_entry_is_not_lost() {
    let set = [
        (
            "`env`",
            "\n[mcp_servers.bark.env]\nBARK_DATA_DIR = \"/data\"",
        ),
        ("`env`", "env = { BARK_DATA_DIR = \"/data\" }"),
        (
            "`env`",
            "env = { CODEX_HOME = \"/somewhere\", BARK_DATA_DIR = \"/data\" }",
        ),
        ("`env_vars`", "env_vars = [\"XDG_RUNTIME_DIR\"]"),
        ("`cwd`", "cwd = \"/tmp\""),
        ("`enabled_tools`", "enabled_tools = [\"who\"]"),
        ("`disabled_tools`", "disabled_tools = [\"send\"]"),
        ("`startup_timeout_sec`", "startup_timeout_sec = 30"),
        ("`tool_timeout_sec`", "tool_timeout_sec = 60"),
        ("`enabled`", "enabled = false"),
        // Codex does not print these.
        ("`required`", "required = true"),
        (
            "`default_tools_approval_mode`",
            "default_tools_approval_mode = \"approve\"",
        ),
        (
            "`supports_parallel_tool_calls`",
            "supports_parallel_tool_calls = true",
        ),
        ("`environment_id`", "environment_id = \"x\""),
        ("`scopes`", "scopes = [\"a\"]"),
        (
            "`tools`",
            "\n[mcp_servers.bark.tools.who]\napproval_mode = \"approve\"",
        ),
        // Codex takes any name, and a later one may know it.
        ("`zzz`", "zzz = 1"),
        // "No tools" is not "all tools", and a file holds no defaults.
        ("`enabled_tools`", "enabled_tools = []"),
        ("`env_vars`", "env_vars = []"),
        ("`enabled`", "enabled = true"),
        // In the same order, however the file has them. `toml` as it is built here gives them sorted anyway, so
        // this row can fail only once a crate of the workspace turns on its `preserve_order`.
        (
            "`cwd`, `env`, `zzz`",
            "zzz = 1\ncwd = \"/tmp\"\nenv = { A = \"b\" }",
        ),
    ];
    for (names, lines) in set {
        let home = Home::with_old(lines);
        let before = (home.kept(), home.settings());
        // Not a plan: nobody shall say yes to what `--write` then refuses.
        let shown = home.fails(&[]);
        for part in [&format!("set {names} for"), OLD, "left alone", "--remove"] {
            assert!(shown.contains(part), "{lines}, {part}: {shown}");
        }
        let why = home.fails(&["--write"]);
        assert!(why.contains(&format!("set {names} for")), "{lines}: {why}");
        assert!(why.contains("nothing changed"), "{lines}: {why}");
        assert_eq!((home.kept(), home.settings()), before, "{lines}");
        assert_eq!(home.calls(), GET.repeat(2), "{lines}");
        home.works(&["--remove"]);
        assert_eq!(home.kept(), None, "{lines}");
    }
}

/// Codex reads more files than the user's, such as one for the whole machine. What `codex mcp add` does to an
/// entry from one of them, nobody here has seen.
#[test]
fn an_entry_that_is_not_in_the_file_of_codex_is_left_alone() {
    let other = entry("/third/place/bark", "");
    let files = [
        None,
        Some("model = \"some\"\n"),
        Some("[mcp_servers.barker]\ncommand = \"/old/place/bark\"\n"),
        // Another entry than the one that Codex uses.
        Some(other.as_str()),
    ];
    for file in files {
        let home = Home::with(&stdio(OLD, r#"["mcp"]"#, "null"));
        if let Some(file) = file {
            home.write(file);
        }
        let before = (home.kept(), home.settings());
        let place = home.path(".codex/config.toml").display().to_string();
        let shown = home.fails(&[]);
        for part in [OLD, "left alone", place.as_str()] {
            assert!(shown.contains(part), "{file:?}, {part}: {shown}");
        }
        let why = home.fails(&["--write"]);
        assert!(why.contains(&place), "{file:?}: {why}");
        assert!(why.contains("nothing changed"), "{file:?}: {why}");
        assert_eq!((home.kept(), home.settings()), before, "{file:?}");
        assert_eq!(home.calls(), GET.repeat(2), "{file:?}");
    }
}

/// Codex's file is another program's, and a user's. Only a file is read, and never the start of a longer
/// one: a pipe under that name would never end, and setup must not wait.
#[test]
fn a_file_of_codex_that_is_no_file_or_too_long_is_not_read() {
    /// As long as a file of Codex may be.
    const LONGEST: u64 = 64 * 1024 * 1024;
    // This Codex says what it has without a look at its file: the script above would wait at a pipe itself.
    let codex = "#!/bin/sh\n[ -n \"$CODEX_HOME\" ] || CODEX_HOME=$HOME/.codex\ncat \"$CODEX_HOME/bark.json\"\n";
    let home = Home::with_codex(codex);
    home.keep(&stdio(OLD, r#"["mcp"]"#, "null"), true);
    let file = home.path(".codex/config.toml");
    let other = |name: &str| home.path("other").join(name);
    make_pipe(&other("pipe"));
    fs::create_dir(other("folder")).unwrap();
    // The entry, and then nothing, which takes no room. One is read, and is no TOML.
    for (name, length) in [("longest", LONGEST), ("longer", LONGEST + 1)] {
        fs::write(other(name), entry(OLD, "enabled = false")).unwrap();
        let file = fs::File::options().append(true).open(other(name)).unwrap();
        file.set_len(length).unwrap();
    }
    for (name, why) in [
        ("pipe", "which is not a file"),
        ("folder", "which is not a file"),
        ("longest", "which is not TOML"),
        ("longer", "which is too long for a file of Codex"),
        ("nowhere", "which cannot be read ("),
    ] {
        std::os::unix::fs::symlink(other(name), &file).unwrap();
        // It may well be in there, as it is in the longer ones: that is not known, and is not denied.
        for args in [&[][..], &["--write"]] {
            let said = home.fails(args);
            let expected = format!(
                "bark cannot tell whether Codex has it from {}, {why}",
                file.display()
            );
            assert!(said.contains(&expected), "{name} {args:?}: {said}");
            assert!(said.contains("left alone"), "{name} {args:?}: {said}");
        }
        // Neither is it known who turned off an entry of this bark.
        home.keep(&stdio(&home.bark(), r#"["mcp"]"#, "null"), false);
        let said = home.works(&[]);
        let expected = format!(
            "bark is already in Codex, but turned off. bark cannot tell whether {} says so, {why}",
            file.display()
        );
        assert!(said.contains(&expected), "{name}: {said}");
        home.keep(&stdio(OLD, r#"["mcp"]"#, "null"), true);
        fs::remove_file(&file).unwrap();
    }
    // The pipe itself, by its own name, and no file at all.
    fs::rename(other("pipe"), &file).unwrap();
    let said = home.fails(&["--write"]);
    assert!(said.contains("which is not a file"), "{said}");
    fs::remove_file(&file).unwrap();
    let said = home.fails(&["--write"]);
    let expected = format!(
        "Codex does not have it from {}, which is not there",
        file.display()
    );
    assert!(said.contains(&expected), "{said}");
    home.keep(&stdio(&home.bark(), r#"["mcp"]"#, "null"), false);
    let said = home.works(&[]);
    let expected = format!("turned off, and not by {}:", file.display());
    assert!(said.contains(&expected), "{said}");
    home.keep(&stdio(OLD, r#"["mcp"]"#, "null"), true);
    assert!(home.kept().unwrap().contains(OLD));
}

/// Only an entry of another bark is looked up in the file. A Codex that was never started has none.
#[test]
fn a_codex_without_a_file_gets_its_server_and_is_known_to_have_it() {
    let home = Home::new();
    assert!(home.works(&[]).contains("Nothing has changed yet"));
    home.works(&["--write"]);
    fs::remove_file(home.path(".codex/config.toml")).unwrap();
    for args in [&[][..], &["--write"]] {
        let again = home.works(args);
        assert!(again.contains("already in Codex"), "{again}");
    }
}

/// Such as one that is no TOML, or an entry without a `command`: Codex 0.180.0 then fails whatever it is asked.
#[test]
fn a_file_that_codex_cannot_read_stops_it_and_stays() {
    for old in [false, true] {
        let home = Home::new();
        if old {
            home.keep(&stdio(OLD, r#"["mcp"]"#, "null"), true);
        }
        home.write("BROKEN\n");
        for args in ALL {
            let why = home.fails(args);
            assert!(why.contains("`codex mcp get bark --json` failed"), "{why}");
            assert!(
                why.contains("failed to load bootstrap configuration"),
                "{why}"
            );
        }
        assert_eq!(home.settings().unwrap(), "BROKEN\n");
        assert_eq!(home.calls(), GET.repeat(3));
    }
}

/// In the folder of a project that the user trusts, Codex answers with the project's entry laid over the
/// user's, and writes only the user's. Setup is about the user's: it must see what it changes.
#[test]
fn in_the_folder_of_a_project_it_sees_and_changes_what_the_user_has() {
    fn project(home: &Home, transport: &str, enabled: bool) {
        fs::create_dir_all(home.path("project/.codex")).unwrap();
        let has = home.path("project/.codex/bark.json");
        fs::write(has, printed(transport, enabled)).unwrap();
    }
    fn inside(home: &Home, args: &[&str]) -> String {
        let mut command = home.command(args);
        told(args, &run(command.current_dir(home.path("project"))))
    }
    let ours = |home: &Home| stdio(&home.bark(), r#"["mcp"]"#, "null");

    // The project has this bark, the user has none.
    let home = Home::new();
    project(&home, &ours(&home), true);
    assert!(inside(&home, &[]).contains("Nothing has changed yet"));
    assert!(inside(&home, &["--write"]).contains("bark is in Codex now"));
    assert!(home.settings().unwrap().contains(&home.bark()));
    // Now both have it. It goes out of the user's, and that is what setup says.
    let gone = inside(&home, &["--remove"]);
    assert!(gone.contains("no longer in Codex"), "{gone}");
    assert_eq!(home.kept(), None);

    // The project has turned its own off.
    let home = Home::new();
    home.works(&["--write"]);
    project(&home, &ours(&home), false);
    assert_eq!(inside(&home, &[]), home.already());

    // Both have another bark, and the project has set something for it.
    let home = Home::with_old("");
    let theirs = stdio(OLD, r#"["mcp"]"#, "null");
    let theirs = theirs.replace(r#""env_vars":[]"#, r#""env_vars":["X"]"#);
    project(&home, &theirs, true);
    assert!(inside(&home, &["--write"]).contains("bark is in Codex now"));
    assert!(home.settings().unwrap().contains(&home.bark()));
}

/// It starts this bark already, so there is nothing to write and nothing to lose.
#[test]
fn an_entry_of_this_bark_keeps_what_somebody_set() {
    let home = Home::new();
    home.keep(
        &stdio(&home.bark(), r#"["mcp"]"#, r#"{"BARK_DATA_DIR":"/data"}"#),
        true,
    );
    let table = "required = true\n\n[mcp_servers.bark.env]\nBARK_DATA_DIR = \"/data\"";
    home.write(&entry(&home.bark(), table));
    let before = (home.kept(), home.settings());
    for args in [&["--write"][..], &[]] {
        let shown = home.works(args);
        assert!(shown.contains("already in Codex"), "{shown}");
    }
    assert_eq!((home.kept(), home.settings()), before);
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
        for args in [&[][..], &["--write"]] {
            let why = home.fails(args);
            assert!(
                why.contains("another server with the name bark, and that one stays as it is"),
                "{transport}: {why}"
            );
        }
        // `--remove` takes out what is bark's, and names what stays: that is no fault. Nothing in the file says whose
        // it is, so it is of another one.
        let config = home.path(".codex/config.toml");
        let elsewhere = format!(
            "bark is not in Codex.\nThe server `bark` that Codex has from another file than {} is not bark's and \
            stays.\n",
            config.display()
        );
        assert_eq!(home.works(&["--remove"]), elsewhere, "{transport}");
        home.write("[mcp_servers.bark]\nurl = \"https://example.invalid/mcp\"\n");
        let named = format!("bark is not in Codex.\n{}", not_barks(&config));
        assert_eq!(home.works(&["--remove"]), named, "{transport}");
        // It cannot say.
        home.write("no");
        let why = home.fails(&["--remove"]);
        let unknown = format!(
            "bark: {} is not TOML, so bark cannot tell whether its server is in Codex\n",
            config.display()
        );
        assert_eq!(why, unknown);
        assert_eq!(home.kept(), before);
        assert_eq!(home.calls(), GET.repeat(5), "{transport}");
    }
}

/// A file of the whole machine may lay another server over bark's. bark's own still goes out of the user's file.
#[test]
fn it_takes_its_own_server_out_from_under_another_one() {
    let other = printed(&stdio("/usr/bin/dog", "[]", "null"), true);
    let codex = |removes: &str| {
        format!(
            "#!/bin/sh\ncase $2 in\nget) cat <<END\n{other}\nEND\n;;\nremove) {removes} ;;\n*) exit 9 ;;\nesac\n"
        )
    };
    let home = Home::with_codex(&codex("echo > \"$HOME/.codex/config.toml\""));
    home.write(&entry(OLD, ""));
    let config = home.path(".codex/config.toml");
    let gone = format!(
        "bark is no longer in Codex. Sessions that are open now keep it until they end.\n\
        The server `bark` that Codex has from another file than {} is not bark's and stays.\n",
        config.display()
    );
    assert_eq!(home.works(&["--remove"]), gone);

    let home = Home::with_codex(&codex(":"));
    home.write(&entry(OLD, ""));
    let why = home.fails(&["--remove"]);
    assert!(why.contains("is still in Codex"), "{why}");
}

/// `codex mcp remove` takes out of the user's file whatever has the name. So it runs only when that is bark's own, and
/// not when Codex has bark's from a file of the whole machine.
#[test]
fn it_never_has_codex_take_out_what_is_not_barks() {
    let theirs = "[mcp_servers.bark]\ncommand = \"/usr/bin/dog\"\nargs = []\n";
    for settings in [None, Some("model = \"some\"\n"), Some(theirs)] {
        for enabled in [true, false] {
            let home = Home::new();
            home.keep(&stdio(OLD, r#"["mcp"]"#, "null"), enabled);
            if let Some(settings) = settings {
                home.write(settings);
            }
            let config = home.path(".codex/config.toml");
            let before = home.settings();
            let still = format!(
                "bark: bark is still in Codex: its server is from another file than {}, which setup does not change, \
                so nothing changed in Codex's servers\n",
                config.display()
            );
            let stays = match settings {
                Some(text) if text == theirs => not_barks(&config),
                _ => String::new(),
            };
            assert_eq!(home.fails(&["--remove"]), format!("{still}{stays}"));
            assert_eq!(home.settings(), before);
            assert_eq!(home.calls(), GET, "{settings:?}");
        }
    }
    // It cannot tell whose the one in the file is.
    let home = Home::with(&stdio(OLD, r#"["mcp"]"#, "null"));
    home.write("no");
    let why = home.fails(&["--remove"]);
    assert!(why.contains("bark cannot tell whether"), "{why}");
    assert_eq!(home.calls(), GET);
}

#[test]
fn a_server_that_is_turned_off_is_not_called_ready() {
    let home = Home::new();
    home.keep(&stdio(&home.bark(), r#"["mcp"]"#, "null"), false);
    let file = home.path(".codex/config.toml").display().to_string();
    // Only a file that says so is named for it. Codex reads others, which setup does not.
    for (lines, says) in [
        ("enabled = false", format!("`enabled = false` in {file}")),
        ("", format!("not by {file}")),
        ("enabled = true", format!("not by {file}")),
    ] {
        home.write(&entry(&home.bark(), lines));
        for args in [&[][..], &["--write"]] {
            let shown = home.works(args);
            assert!(shown.contains("turned off"), "{shown}");
            assert!(shown.contains(&says), "{lines}: {shown}");
        }
    }
    fs::remove_file(home.path(".codex/config.toml")).unwrap();
    assert!(home.works(&[]).contains(&format!("not by {file}")));
    assert_eq!(home.calls(), GET.repeat(7));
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
        // The answer has the variables of the entry in full, and one of them may be a secret.
        r#""SECRETWORD""#,
        r#"{"name":"bark","enabled":true,"transport":{"env":{"TOKEN":"SECRETWORD"},}}"#,
    ] {
        let text =
            format!("#!/bin/sh\necho \"$*\" >> \"$HOME/.codex/calls\"\ncat <<'END'\n{odd}\nEND\n");
        let home = Home::with_codex(&text);
        for args in ALL {
            let why = home.fails(args);
            assert!(why.contains("codex mcp get bark --json"), "{odd}: {why}");
            assert!(!why.contains("SECRETWORD"), "{why}");
            assert!(why.contains("nothing changed"), "{odd}: {why}");
        }
        assert_eq!(home.calls(), GET.repeat(3), "{odd}");
    }
}

/// Such as a configuration that Codex cannot read. That is not the same as "bark is not there": after a wrong
/// "not there", an entry would be replaced. So only the very sentence of Codex counts, as the last thing it says.
#[test]
fn a_codex_that_fails_is_not_taken_for_one_without_bark() {
    for says in [
        "Error: failed to load bootstrap configuration",
        "Error: No MCP server named 'barker' found.",
        "Error: No MCP server named 'bark' found. Did you mean 'barks'?",
        "Error: failed to load bootstrap configuration\n\nCaused by:\n    No MCP server named 'bark' found.",
        "Error: No MCP server named 'bark' found.\nError: something else",
        "Error: No MCP server named 'bark' found.\n",
        // Codex repeats what the file says, as it is.
        "Error: failed\n\nCaused by:\n    unknown variant `a\u{1b}[2Kb\nbark: run this`, expected `catalog`",
    ] {
        let text = format!(
            "#!/bin/sh\necho \"$*\" >> \"$HOME/.codex/calls\"\ncat >&2 <<'END'\n{says}\nEND\nexit 1\n"
        );
        let home = Home::with_codex(&text);
        for args in ALL {
            let why = home.fails(args);
            let (first, rest) = why.split_once('\n').unwrap();
            assert_eq!(
                first,
                "bark: `codex mcp get bark --json` failed. Codex said:"
            );
            // No line of Codex stands where one of bark could, and nothing of it moves the cursor.
            let lines: Vec<_> = rest.lines().collect();
            let indented = |line: &&str| line.is_empty() || line.starts_with("    ");
            assert!(lines.iter().all(indented), "{why}");
            assert!(!why.contains('\u{1b}'), "{why:?}");
            let said: Vec<_> = says
                .lines()
                .map(|line| line.replace('\u{1b}', r"\u{1b}"))
                .collect();
            let shown: Vec<_> = lines
                .iter()
                .map(|line| line.strip_prefix("    ").unwrap_or(line))
                .collect();
            assert_eq!(shown[..said.len()], said, "{why}");
        }
        assert_eq!(home.calls(), GET.repeat(3), "{says}");
    }
}

/// Codex 0.180.0 writes one when its folder is below the system's folder for temporary files.
#[test]
fn a_warning_of_codex_before_its_answer_hides_nothing() {
    let warns = "echo 'WARNING: proceeding, even though we could not create PATH aliases' >&2\n";
    let home = Home::with_codex(&CODEX.replacen('\n', &format!("\n{warns}"), 1));
    assert!(home.works(&[]).contains("Nothing has changed yet"));
    let done = home.works(&["--write"]);
    assert!(done.contains("bark is in Codex now"), "{done}");
    assert!(home.works(&[]).contains("already in Codex"));
    let gone = home.works(&["--remove"]);
    assert!(gone.contains("no longer in Codex"), "{gone}");
}

/// Codex also reads files that only an administrator writes, and what they say comes before the user's. Setup
/// changes the user's file and says what it could not change. But only what it has seen: it reads the file first.
#[test]
fn it_says_when_codex_still_answers_otherwise_after_a_change() {
    let missing = "{ echo \"Error: No MCP server named 'bark' found.\" >&2; exit 1; }";
    // It says what it has, and yes to everything else. `add` writes the file if told so, and what it has
    // after that is another thing.
    let codex = |before: &str, after: &str, writes: bool| {
        let adds = if writes {
            "printf '[mcp_servers.bark]\\ncommand = \"%s\"\\nargs = [\"mcp\"]\\n' \"$5\" > \"$HOME/.codex/config.toml\""
        } else {
            ":"
        };
        format!(
            "#!/bin/sh\nbefore() {{\n{before}\n}}\nafter() {{\n{after}\n}}\ncase $2 in\n\
            get) if [ -e \"$HOME/added\" ]; then after; else before; fi ;;\n\
            add) {adds}; : > \"$HOME/added\" ;;\nesac\n"
        )
    };
    let answer = |command: &str, enabled: bool| {
        let server = printed(&stdio(command, r#"["mcp"]"#, "null"), enabled);
        format!("cat <<END\n{server}\nEND")
    };
    let other = ["is written", "another file", "does not change"];
    for (after, writes, parts) in [
        (answer("/etc/bark", true), true, &other[..]),
        (answer("$HOME/bin/bark", false), true, &other[..]),
        (
            missing.into(),
            true,
            &["is written", "says that it has none"][..],
        ),
        // Nothing of it is in the file, so setup does not say that it is.
        (
            missing.into(),
            false,
            &["is still not in Codex", "did not fail"][..],
        ),
        (
            answer("/etc/bark", true),
            false,
            &["is still not in Codex", "did not fail"][..],
        ),
    ] {
        let home = Home::with_codex(&codex(missing, &after, writes));
        let why = home.fails(&["--write"]);
        let file = home.path(".codex/config.toml").display().to_string();
        for part in parts.iter().copied().chain(writes.then_some(file.as_str())) {
            assert!(why.contains(part), "{after}, {writes}, {part}: {why}");
        }
        assert_eq!(why.contains("is written"), writes, "{why}");
    }

    let ours = answer("$HOME/bin/bark", true);
    let gone = ["has none now", "another file", "does not change"];
    let stays = ["is still in Codex", "did not fail"];
    for (settings, parts) in [
        (None, &gone[..]),
        (Some("model = \"some\"\n".to_owned()), &gone[..]),
        // It is still in the file, so no other file is blamed.
        (Some(entry("/any/bark", "")), &stays[..]),
        (Some("BROKEN [".into()), &stays[..]),
    ] {
        // What `remove` leaves of the file, in which bark's own was.
        let leaves = match &settings {
            None => "rm \"$HOME/.codex/config.toml\"".to_owned(),
            Some(text) => format!("cat > \"$HOME/.codex/config.toml\" <<'END'\n{text}\nEND"),
        };
        let removes = format!("case $2 in\nremove) {leaves}\n;;\n");
        let home =
            Home::with_codex(&codex(&ours, &ours, false).replacen("case $2 in\n", &removes, 1));
        home.write(&entry(OLD, ""));
        let why = home.fails(&["--remove"]);
        let file = home.path(".codex/config.toml").display().to_string();
        for part in parts {
            assert!(why.contains(part), "{settings:?}, {part}: {why}");
        }
        assert_eq!(why.contains(&file), why.contains("has none now"), "{why}");
    }

    let refuses =
        format!("#!/bin/sh\n[ \"$2\" != get ] || {missing}\necho 'no room' >&2\nexit 3\n");
    let home = Home::with_codex(&refuses);
    let why = home.fails(&["--write"]);
    assert!(why.contains("`codex mcp add bark -- "), "{why}");
    assert!(why.contains("no room"), "{why}");
}

/// Codex's own error has no end that setup knows.
#[test]
fn a_long_error_of_codex_is_cut() {
    let text = "#!/bin/sh\ni=0\nwhile [ $i -lt 400 ]; do echo \"line $i\" >&2; i=$((i+1)); done\n\
        head -c 300000 /dev/zero | tr '\\0' x >&2\nexit 1\n";
    let home = Home::with_codex(text);
    let why = home.fails(&[]);
    assert!(why.len() < 4_000, "{}", why.len());
    assert!(why.contains("    line 0\n"), "{why}");
    assert!(why.contains("more lines"), "{why}");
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

/// A part of the PATH that is no full path, or an empty one, leads to whatever lies where somebody stands: the
/// folder of a project, which somebody else wrote. A `codex` there is nobody's Codex, and it is not started.
#[test]
fn a_codex_that_only_the_folder_where_this_runs_has_is_not_taken() {
    let home = Home::new();
    for path in ["bin:/nowhere", "./bin:/nowhere", "/nowhere::/nowhere/bin"] {
        let here = if path.contains("::") { "bin" } else { "." };
        let ran = |args: &[&str]| {
            let mut command = home.command(args);
            command.env("PATH", path).current_dir(home.path(here));
            run(&mut command)
        };
        let shown = ran(&[]);
        assert_eq!(shown.status.code(), Some(4), "{path}: {shown:?}");
        let why = why(&ran(&["--write"]));
        assert!(why.contains("`codex` is not on the PATH"), "{path}: {why}");
        assert_eq!(ran(&["--remove"]).status.code(), Some(4), "{path}");
        assert_eq!(home.calls(), "", "{path}");
    }
    // A full path after such a part still counts.
    let mut command = home.command(&[]);
    command.env("PATH", format!(":.:{}", home.path("bin").display()));
    let shown = said(&run(command.current_dir(home.path("bin"))));
    assert!(shown.contains("Nothing has changed yet"), "{shown}");
    // A folder of that name, or a file that cannot be run, is no Codex.
    let home = Home::new();
    fs::remove_file(home.path("bin/codex")).unwrap();
    fs::create_dir(home.path("bin/codex")).unwrap();
    fs::write(home.path("other/codex"), "#!/bin/sh\necho no\n").unwrap();
    let mut command = home.command(&[]);
    command.env("PATH", format!("{}:bin", home.path("other").display()));
    let ran = run(command.current_dir(home.root.path()));
    assert_eq!(ran.status.code(), Some(4), "{ran:?}");
    let said = String::from_utf8(ran.stdout).unwrap();
    assert!(said.contains("PATH"), "{said}");
}

/// Such a home is meant from where somebody stands, and `codex` is started elsewhere.
#[test]
fn a_home_that_is_no_full_path_stays_the_same_one() {
    let home = Home::new();
    let name = home.root.path().file_name().unwrap();
    let here = home.root.path().parent().unwrap();
    let ran = |args: &[&str]| {
        let mut command = home.command(args);
        let said = told(args, &run(command.current_dir(here).env("HOME", name)));
        assert!(!said.contains("not in Codex"), "{args:?}: {said}");
        said
    };
    let file = home.path(".codex/config.toml").display().to_string();
    assert!(ran(&[]).contains(&file));
    ran(&["--write"]);
    assert!(home.kept().is_some());
    ran(&["--remove"]);
    assert_eq!(home.kept(), None);
}

#[test]
fn without_codex_it_says_that_codex_is_missing() {
    let home = Home::new();
    fs::remove_file(home.path("bin/codex")).unwrap();
    // For whoever wants to add it. Asked only what it would do, it says the same and that is no fault.
    let why = home.fails(&["--write"]);
    assert!(why.contains("`codex`"), "{why}");
    assert!(why.contains("PATH"), "{why}");
}

/// Whoever took Codex away, or runs this from a shell that does not find it, must hear what is left of bark. Only
/// `codex` takes a server out, but the file says whether there is one. With nothing there, nothing is wrong.
#[test]
fn without_codex_it_says_what_is_left_of_bark() {
    let home = Home::new();
    home.works(&["--write"]);
    fs::remove_file(home.path("bin/codex")).unwrap();
    let config = home.path(".codex/config.toml");
    let kept = fs::read_to_string(&config).unwrap();
    let file = config.display();
    let left = format!(
        "bark: bark's server is still in {file}: bark finds no Codex to take it out, `codex` is not on the PATH\n"
    );
    assert_eq!(home.fails(&["--remove"]), left);
    // Whichever bark it starts.
    let old = kept.replace(&home.bark(), OLD);
    assert_ne!(old, kept);
    fs::write(&config, &old).unwrap();
    assert_eq!(home.fails(&["--remove"]), left);
    assert_eq!(fs::read_to_string(&config).unwrap(), old);

    // It cannot say.
    fs::write(&config, "zebra = [").unwrap();
    let why = home.fails(&["--remove"]);
    let unknown =
        format!("bark: {file} is not TOML, so bark cannot tell whether its server is in Codex: ");
    assert!(why.starts_with(&unknown), "{why}");

    // Nothing of bark: no such server, no file, no folder. One of somebody else that has its name is said, and not
    // with 4: bark does not show what is said with that.
    let nothing = format!(
        "bark is not in Codex: {file} has nothing of bark, and `codex` is not on the PATH.\n"
    );
    let no_fault = |code: i32, more: &str| {
        let ran = run(&mut home.command(&["--remove"]));
        assert!(ran.stderr.is_empty(), "{ran:?}");
        let said = String::from_utf8(ran.stdout).unwrap();
        let expected = format!("{nothing}{more}");
        assert_eq!((ran.status.code(), said), (Some(code), expected));
    };
    fs::write(&config, "model = \"o\"\n").unwrap();
    no_fault(4, "");
    for other in [
        "[mcp_servers]\nbark = 5\n",
        "[mcp_servers.bark]\nurl = \"https://example.invalid/mcp\"\n",
        "[mcp_servers.bark]\ncommand = \"dog\"\nargs = [\"mcp\"]\n",
        "[mcp_servers.bark]\ncommand = \"/bin/bark\"\nargs = [\"at\", \"cats\"]\n",
    ] {
        fs::write(&config, other).unwrap();
        no_fault(0, &not_barks(&config));
        assert_eq!(fs::read_to_string(&config).unwrap(), other);
    }
    fs::remove_file(&config).unwrap();
    no_fault(4, "");
    // A link to nothing: something was meant to be there, and it may have bark.
    symlink(home.path("away.toml"), &config).unwrap();
    let why = home.fails(&["--remove"]);
    let unknown = format!("bark: {file} cannot be read (");
    assert!(why.starts_with(&unknown), "{why}");
    assert!(
        why.contains("bark cannot tell whether its server is in Codex"),
        "{why}"
    );
    fs::remove_dir_all(home.path(".codex")).unwrap();
    no_fault(4, "");
}

/// A Codex that is kept somewhere else has its file there, and the usual place says nothing about it.
#[test]
fn without_codex_it_looks_where_that_codex_is_kept() {
    let home = Home::new();
    home.works(&["--write"]);
    fs::remove_file(home.path("bin/codex")).unwrap();
    let remove = || {
        let mut command = home.command(&["--remove"]);
        run(command.env("CODEX_HOME", home.path("other")))
    };
    let ran = remove();
    assert_eq!(ran.status.code(), Some(4), "{ran:?}");
    let config = home.path("other/config.toml");
    let named = config.display().to_string();
    assert!(String::from_utf8(ran.stdout).unwrap().contains(&named));
    fs::rename(home.path(".codex/config.toml"), &config).unwrap();
    let why = why(&remove());
    let left = format!("bark: bark's server is still in {named}: ");
    assert!(why.starts_with(&left), "{why}");
}

/// It would not know its own entry again.
#[test]
fn a_bark_with_another_name_is_refused() {
    let home = Home::new();
    let barker = home.path("bin/barker");
    write_program(&barker, "#!/bin/sh\n");
    for args in ALL {
        let mut command = home.program(PROGRAM);
        command.arg("--bark").arg(&barker).arg("setup").args(args);
        let why = why(&run(&mut command));
        assert!(why.contains("must have the name `bark`"), "{why}");
    }
    assert_eq!(home.calls(), "");
}

/// Codex starts what the entry says, from the folder of each session and with a PATH of its own. So the entry
/// must say where the file is, whoever starts it from wherever.
#[test]
fn a_bark_that_is_no_full_path_of_a_file_is_refused() {
    let home = Home::new();
    fs::create_dir_all(home.path("folder/bark")).unwrap();
    fs::write(home.path("other/bark"), "").unwrap();
    let file = home.bark();
    for bark in [
        "bark",
        "./bark",
        "../bin/bark",
        &format!("{file}/"),
        &home.path("nowhere/bark").display().to_string(),
        &home.path("folder/bark").display().to_string(),
        // A file, but none that can be run.
        &home.path("other/bark").display().to_string(),
    ] {
        for args in ALL {
            let mut command = home.program(PROGRAM);
            command.args(["--bark", bark, "setup"]).args(args);
            // Where the short ones would find it.
            let why = why(&run(command.current_dir(home.path("bin"))));
            assert!(why.contains("nothing changed"), "{bark}: {why}");
            assert!(
                why.contains("full path") || why.contains("no program"),
                "{bark}: {why}"
            );
            // To take bark out, nobody needs one. Said so that it can be typed: bark always names itself.
            let leave = why.ends_with(
                ", so nothing changed in Codex's servers. `bark-codex setup --remove` takes bark out, whichever one it starts\n",
            );
            assert_eq!(leave, args == ["--remove"], "{bark}: {why}");
        }
    }
    assert_eq!(home.calls(), "");
    assert_eq!(home.kept(), None);
}

/// Until `bark setup` starts it, somebody runs it by hand, and it lies next to bark.
#[test]
fn without_a_bark_it_takes_the_one_next_to_it() {
    let home = Home::new();
    let own = home.path("bin/bark-codex");
    copy_program(Path::new(PROGRAM), &own);
    let alone = |args: &[&str]| {
        let mut alone = home.program(&own);
        alone.arg("setup").args(args);
        run(&mut alone)
    };
    let shown = said(&alone(&[]));
    assert!(
        shown.contains(&format!("codex mcp add bark -- {} mcp", home.bark())),
        "{shown}"
    );

    // A folder with that name is no bark.
    fs::remove_file(home.bark()).unwrap();
    for folder in [false, true] {
        if folder {
            fs::create_dir(home.bark()).unwrap();
        }
        for args in [&[][..], &["--write"]] {
            let why = why(&alone(args));
            assert!(why.contains(&home.bark()), "{why}");
            assert!(why.contains("--bark"), "{why}");
        }
    }
    assert_eq!(home.calls(), GET);
}

/// Whoever deleted the program first must still get its entry out of Codex.
#[test]
fn it_takes_bark_out_also_when_there_is_no_bark_any_more() {
    let home = Home::with_old("");
    fs::remove_file(home.bark()).unwrap();
    let own = home.path("other/bark-codex");
    copy_program(Path::new(PROGRAM), &own);
    let mut alone = home.program(&own);
    let gone = said(&run(alone.args(["setup", "--remove"])));
    assert!(gone.contains("no longer in Codex"), "{gone}");
    assert_eq!(home.kept(), None);
    let left = said(&run(&mut alone));
    assert!(left.contains("is not in Codex"), "{left}");
}

/// The whole of it: bark asks an extension nothing else until this is exactly what it says.
#[test]
fn it_says_which_version_it_is_and_that_it_is_an_extension_of_bark() {
    let ran = run(Command::new(PROGRAM).arg("--version"));
    let commit = match option_env!("BARK_COMMIT") {
        None | Some("") => String::new(),
        Some(commit) => format!(" ({commit})"),
    };
    let expected = format!(
        "bark-codex {}{commit}\nbark extension 1\n",
        env!("CARGO_PKG_VERSION")
    );
    assert_eq!(said(&ran), expected);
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

/// How `setup` alone ends says which of four it is, so that bark need not read the sentences.
#[test]
fn showing_ends_with_a_number_for_what_writing_would_do() {
    let shows = Home::shows;
    // It would add something: the plan.
    let home = Home::new();
    let (code, plan) = shows(&home);
    assert_eq!(code, Some(0), "{plan}");
    assert!(plan.contains("Nothing has changed yet"), "{plan}");

    // It would replace the server of another bark: the plan too.
    let old = Home::with(&stdio(OLD, r#"["mcp"]"#, "null"));
    old.write(&entry(OLD, ""));
    let (code, plan) = shows(&old);
    assert_eq!(code, Some(0), "{plan}");
    assert!(plan.contains("It would replace"), "{plan}");

    // All of it is there: nothing to do. Adding it a second time is no fault, as before.
    home.works(&["--write"]);
    let same = (Some(3), home.already());
    assert_eq!(shows(&home), same);
    let again = run(&mut home.command(&["--write"]));
    assert_eq!(again.status.code(), Some(0), "{again:?}");
    assert_eq!(again.stdout, home.already().as_bytes());

    // The server is there, and nobody has said whether bark wakes: that is something to do.
    fs::remove_file(home.switch()).unwrap();
    let (code, plan) = shows(&home);
    assert_eq!(code, Some(0), "{plan}");
    assert!(plan.contains("Nothing has changed yet"), "{plan}");

    // Turned off by somebody: setup would not turn it on, so nothing to do either.
    home.keep(&stdio(&home.bark(), r#"["mcp"]"#, "null"), false);
    let (code, off) = shows(&home);
    assert_eq!(code, Some(3), "{off}");
    assert!(off.contains("turned off"), "{off}");

    // It cannot: what `--write` would refuse is refused here already, so nobody says yes to it.
    let kept = Home::with_old("startup_timeout_sec = 30");
    for args in [&[][..], &["--write"]] {
        let why = kept.fails(args);
        assert!(why.contains("left alone"), "{why}");
        assert!(why.contains("`startup_timeout_sec`"), "{why}");
        // What bark's user types: `setup --remove` alone, after `bark`, would be Claude Code's.
        assert!(
            why.ends_with("drop. `bark setup codex --remove` takes it out\n"),
            "{why}"
        );
    }

    // There is no Codex: one sentence, and that is no fault. Only for the question what it would do.
    fs::remove_file(home.path("bin/codex")).unwrap();
    let absent = "bark finds no Codex: `codex` is not on the PATH.\n";
    assert_eq!(shows(&home), (Some(4), absent.to_owned()));
    // It comes before all else: whatever else is wrong is nothing to somebody without a Codex.
    let mut command = home.program(PROGRAM);
    command.args(["--bark", "/somewhere/dog", "setup"]);
    let ran = run(command.env("CODEX_HOME", "not/a/full/path"));
    assert_eq!((ran.status.code(), ran.stdout), (Some(4), absent.into()));
    let why = home.fails(&["--write"]);
    assert!(why.contains("`codex` is not on the PATH"), "{why}");
}

/// It is on with bark's server, unless somebody has said otherwise. After that only a word about it changes it:
/// whoever writes the server again has said nothing about that.
#[test]
fn what_somebody_said_about_waking_changes_by_its_own_word_only() {
    let home = Home::new();
    let switch = home.switch();
    let wakes = || home.turned();
    home.works(&["--write"]);
    assert_eq!(home.works(&["--write", "--no-wake"]), home.sleeps());

    let said = home.works(&["--write", "--wake"]);
    let again = "Sessions that are open now must be started again for that.\n";
    let wakes_now = home.wakes();
    assert_eq!(
        said,
        format!("bark is already in Codex.\n{wakes_now}{again}")
    );
    assert_eq!(wakes().unwrap(), "wake = true");
    for args in [&[][..], &["--write"]] {
        assert_eq!(
            home.works(args),
            format!("bark is already in Codex.\n{wakes_now}")
        );
        assert_eq!(wakes().unwrap(), "wake = true");
    }
    // Off holds at once, so nothing is said about sessions that are open.
    assert_eq!(home.works(&["--write", "--no-wake"]), home.sleeps());
    assert_eq!(wakes().unwrap(), "wake = false");
    let off = format!("bark is already in Codex.\n{}", home.sleeps());
    assert_eq!(home.shows(), (Some(3), off.clone()));
    assert_eq!(home.works(&["--write"]), off);
    assert_eq!(wakes().unwrap(), "wake = false");

    home.works(&["--write", "--wake"]);
    let deleted = format!("Waking is off: {} is deleted.\n", switch.display());
    let gone = home.works(&["--remove"]);
    assert!(
        gone.starts_with(&format!("{deleted}bark is no longer in Codex.")),
        "{gone}"
    );
    assert!(!switch.exists(), "it goes with the server");
    // Also when the server went in another way.
    fs::write(&switch, "wake = true\n").unwrap();
    assert_eq!(
        home.works(&["--remove"]),
        format!("{deleted}bark is not in Codex.\n")
    );
    assert!(!switch.exists());
    assert_eq!(home.works(&["--remove"]), "bark is not in Codex.\n");
    // Both at once, in a Codex without bark. And nothing is left beside the file.
    assert!(
        home.works(&["--write", "--wake"])
            .contains("bark is in Codex now")
    );
    assert_eq!(wakes().unwrap(), "wake = true");
    let names = fs::read_dir(home.path(".codex")).unwrap();
    let mut names = names.map(|it| it.unwrap().file_name().into_string().unwrap());
    assert!(!names.any(|name| name.contains("new")));
}

#[test]
fn waking_changes_only_together_with_writing() {
    let home = Home::new();
    let calls = home.calls();
    for args in [
        &["--wake"][..],
        &["--no-wake"],
        &["--remove", "--wake"],
        &["--write", "--wake", "--no-wake"],
    ] {
        assert!(!home.fails(args).is_empty(), "{args:?}");
    }
    assert_eq!(home.calls(), calls);
    assert!(!home.switch().exists());
    // Where the server of bark is not, nothing would wake: another server has the name.
    home.keep(&stdio("/usr/bin/other", "[]", "null"), true);
    for args in [&["--write", "--wake"][..], &["--write"]] {
        home.fails(args);
        assert!(!home.switch().exists(), "{args:?}");
    }
    // Nor where Codex does not take it.
    let refuses = "\"mcp add\")\n    echo no >&2\n    exit 1\n";
    let home = Home::with_codex(&CODEX.replace("\"mcp add\")\n", refuses));
    home.fails(&["--write"]);
    assert!(!home.switch().exists());
}

/// Such as with a bark from before it could wake. The yes is for that alone, so the plan says no more.
#[test]
fn a_codex_that_has_bark_gets_waking_after_a_yes() {
    let home = Home::new();
    home.works(&["--write"]);
    fs::remove_file(home.switch()).unwrap();
    let kept = home.kept();
    let plan = format!(
        "bark is in Codex, and nobody has said yet whether it may wake a session. Nothing has changed yet.\n\n{}",
        home.will_wake()
    );
    assert_eq!(home.shows(), (Some(0), plan));
    assert_eq!(home.turned(), None, "nobody has said yes");
    let calls = home.calls();
    assert_eq!(
        home.works(&["--write"]),
        format!(
            "{}Sessions that are open now must be started again for that.\n",
            home.already()
        )
    );
    assert_eq!(home.turned().unwrap(), "wake = true");
    assert_eq!(home.kept(), kept);
    assert_eq!(home.calls(), format!("{calls}{GET}"));
    assert_eq!(home.shows(), (Some(3), home.already()));
}

/// Somebody turned bark off in Codex. Nothing would wake there, so waking waits until the server is on again.
#[test]
fn waking_is_not_turned_on_for_a_server_that_is_turned_off() {
    let home = Home::new();
    let ours = stdio(&home.bark(), "[\"mcp\"]", "null");
    home.keep(&ours, false);
    let (code, said) = home.shows();
    assert_eq!(code, Some(3), "{said}");
    assert!(said.ends_with(&home.sleeps()), "{said}");
    assert_eq!(home.works(&["--write"]), said);
    assert_eq!(home.turned(), None);
    home.keep(&ours, true);
    assert_eq!(home.shows().0, Some(0));
    // By its own word it is.
    home.keep(&ours, false);
    home.works(&["--write", "--wake"]);
    assert_eq!(home.turned().unwrap(), "wake = true");
}

/// Whoever wants bark without waking says so first, and it is never on, not even for a moment. Where Codex has no
/// folder yet, bark makes none, so there it is said afterwards. The plan names the order that works.
#[test]
fn bark_goes_into_codex_without_waking_in_either_order() {
    // It says how the switch stands while Codex adds the server.
    let looks = "\"mcp add\")\n    mkdir -p \"$CODEX_HOME\"\n    cat \"$CODEX_HOME/bark.toml\" > \"$HOME/then\" 2>&1\n";
    let codex = CODEX.replace("\"mcp add\")\n", looks);
    let home = Home::with_codex(&codex);
    assert!(home.works(&[]).ends_with(&home.will_wake()));
    assert_eq!(home.works(&["--write", "--no-wake"]), home.sleeps());
    let (code, plan) = home.shows();
    assert_eq!(code, Some(0), "{plan}");
    assert!(
        plan.ends_with(&format!("config.toml.\n\n{}", home.sleeps())),
        "{plan}"
    );
    assert!(home.works(&["--write"]).ends_with(&home.sleeps()));
    assert_eq!(home.turned().unwrap(), "wake = false");
    let then = fs::read_to_string(home.path("then")).unwrap();
    assert!(then.ends_with("wake = false\n"), "{then}");

    let home = Home::with_codex(&codex);
    fs::remove_dir(home.path(".codex")).unwrap();
    let after = home
        .will_wake()
        .replace("now or later", "once bark is in Codex");
    let shown = home.works(&[]);
    assert!(shown.ends_with(&after), "{shown}");
    // Whoever says it first all the same hears that it does not last.
    let why = home.fails(&["--write", "--no-wake"]);
    let off = format!(
        "bark: waking is off, but bark could not keep that: cannot write {}: ",
        home.switch().display()
    );
    assert!(why.starts_with(&off), "{why}");
    assert!(
        why.ends_with(". A later `bark setup codex --write` turns it on\n"),
        "{why}"
    );
    assert!(!home.path(".codex").exists());
    assert!(home.works(&["--write"]).ends_with(&home.wakes()));
    assert_eq!(home.works(&["--write", "--no-wake"]), home.sleeps());
    assert!(home.works(&["--write"]).ends_with(&home.sleeps()));
    assert_eq!(home.turned().unwrap(), "wake = false");
}

/// Each place of Codex has its own switch: the server that is started for it knows that place.
#[test]
fn the_switch_lies_where_codex_is_kept() {
    let home = Home::new();
    let place = home.path("other");
    let mut command = home.command(&["--write", "--wake"]);
    said(&run(command.env("CODEX_HOME", &place)));
    assert!(place.join("bark.toml").exists());
    assert!(!home.switch().exists());
}

/// Such as one that somebody wrote by hand. It wakes nobody, and setup says so and changes it only when told.
#[test]
fn a_switch_that_says_neither_is_named() {
    let home = Home::new();
    home.works(&["--write"]);
    let switch = home.switch();
    for text in ["wake = \"yes\"\n", ""] {
        fs::write(&switch, text).unwrap();
        for args in [&[][..], &["--write"]] {
            let said = home.works(args);
            let expected = format!("{} does not say whether it may", switch.display());
            assert!(said.contains(&expected), "{args:?}: {said}");
        }
        assert_eq!(home.shows().0, Some(3), "it stays, so nothing to do");
        assert_eq!(fs::read_to_string(&switch).unwrap(), text);
        assert_eq!(home.works(&["--write", "--no-wake"]), home.sleeps());
        assert_eq!(
            fs::read_to_string(&switch).unwrap().lines().last(),
            Some("wake = false")
        );
    }
    // With its one key, whatever that says, it is bark's.
    fs::write(&switch, "wake = \"yes\"\n").unwrap();
    home.works(&["--remove"]);
    assert!(!switch.exists());
}

/// Somebody who takes bark out and puts it back has not said yes meanwhile. bark itself sends people that way, when
/// the entry has something that it cannot write again.
#[test]
fn a_no_outlives_bark() {
    // An empty one is what a full disk leaves of a no.
    for no in ["wake = false\n", "", "# not now\n"] {
        let home = Home::new();
        home.works(&["--write"]);
        fs::write(home.switch(), no).unwrap();
        for is in ["bark is no longer in Codex", "bark is not in Codex"] {
            let gone = home.works(&["--remove"]);
            assert!(gone.starts_with(is), "{gone}");
            assert!(gone.ends_with(&home.no_stays()), "{gone}");
            assert_eq!(gone.matches("aking").count(), 1, "{gone}");
            assert_eq!(fs::read_to_string(home.switch()).unwrap(), no);
        }
        let back = home.works(&["--write"]);
        assert!(back.contains("bark is in Codex now"), "{back}");
        assert!(
            back.contains("bark does not wake a Codex session"),
            "{back}"
        );
        assert_eq!(fs::read_to_string(home.switch()).unwrap(), no);

        // It is nothing of bark that stays: where the rest is gone, there is nothing to say.
        home.works(&["--remove"]);
        fs::remove_file(home.path("bin/codex")).unwrap();
        let ran = run(&mut home.command(&["--remove"]));
        assert_eq!(ran.status.code(), Some(4), "{ran:?}");
        let said = String::from_utf8(ran.stdout).unwrap();
        assert!(
            !said.contains("bark.toml") && !said.contains("aking"),
            "{said}"
        );
        assert!(ran.stderr.is_empty() && home.switch().exists());
    }
}

/// bark wakes only with a file that it can turn off itself. Any other one is somebody's: bark wakes nobody with it,
/// neither replaces nor deletes it, and says why.
#[test]
fn a_switch_that_is_not_a_plain_file_of_bark_stays_and_wakes_nobody() {
    type Make = fn(&Path);
    let on = "wake = true\n";
    let more = "holds more than bark writes";
    let cases: [(&str, Make); 7] = [
        (more, |at| {
            fs::write(at, "wake = true\nzebra = 1\n").unwrap()
        }),
        (more, |at| fs::write(at, "[zebra]\n").unwrap()),
        ("is not TOML", |at| fs::write(at, "zebra\n").unwrap()),
        ("is not TOML", |at| fs::write(at, b"\xff = true\n").unwrap()),
        ("is not a file", |at| fs::create_dir(at).unwrap()),
        ("is too long", |at| {
            fs::write(at, format!("wake = true\n{}", "#\n".repeat(4096))).unwrap()
        }),
        ("is a link", |at| {
            symlink(at.with_file_name("real.toml"), at).unwrap()
        }),
    ];
    for (why, make) in cases {
        let home = Home::new();
        let switch = home.switch();
        fs::write(switch.with_file_name("real.toml"), on).unwrap();
        make(&switch);
        let before = fs::symlink_metadata(&switch).unwrap();
        let named = format!("{} {why}", switch.display());
        let refused = home.fails(&["--write", "--wake"]);
        assert!(
            refused.contains(&named) && refused.contains("nothing changed"),
            "{refused}"
        );
        assert_eq!(home.kept(), None, "{why}");
        let nobody = "bark does not wake a Codex session: ";
        for args in [&["--write"][..], &[], &["--write", "--no-wake"]] {
            let said = home.works(args);
            assert!(
                said.contains(&format!("{nobody}{named}")),
                "{args:?}: {said}"
            );
            assert!(!said.contains("zebra"), "{said}");
        }
        assert_eq!(home.shows().0, Some(3), "{why}");
        let asked = [
            "wake",
            "--ask",
            "--thread",
            "01a2a98a-1401-72b2-8781-e1867bc7a7ec",
        ];
        let asked = run(home.program(PROGRAM).args(asked));
        assert_eq!(asked.status.code(), Some(3), "{why}: {asked:?}");
        for is in ["bark is no longer in Codex", "bark is not in Codex"] {
            let gone = home.works(&["--remove"]);
            assert!(
                gone.contains(&named) && gone.contains("so it stays"),
                "{gone}"
            );
            assert!(gone.contains(is), "{gone}");
        }
        let after = fs::symlink_metadata(&switch).unwrap();
        assert_eq!(
            (after.ino(), after.len()),
            (before.ino(), before.len()),
            "{why}"
        );
        assert_eq!(
            fs::read_to_string(switch.with_file_name("real.toml")).unwrap(),
            on
        );
    }
}

/// It may say yes: then bark wakes again as soon as somebody can read it. So nobody hears that waking is off for
/// good, and the rest goes on.
#[test]
fn a_switch_that_cannot_be_read_is_a_fault_for_whoever_wants_waking_off() {
    let home = Home::new();
    home.works(&["--write"]);
    let mode = |mode| fs::set_permissions(home.switch(), Permissions::from_mode(mode)).unwrap();
    mode(0o000);
    let unread = format!("{} cannot be read (", home.switch().display());
    for args in [&[][..], &["--write"]] {
        let said = home.works(args);
        assert!(said.contains(&unread), "{args:?}: {said}");
    }
    let refused = home.fails(&["--write", "--wake"]);
    assert!(refused.contains(&unread), "{refused}");
    let fault = "), so it stays, and bark cannot tell whether it turns waking on\n";
    let is_said = |why: &str| {
        assert!(why.starts_with(&format!("bark: {unread}")), "{why}");
        assert!(why.ends_with(fault), "{why}");
    };
    is_said(&home.fails(&["--write", "--no-wake"]));
    // The server goes all the same. And it is no less a fault when there is no server.
    for is in ["bark is no longer in Codex", "bark is not in Codex"] {
        let ran = run(&mut home.command(&["--remove"]));
        assert_eq!(ran.status.code(), Some(1), "{ran:?}");
        let said = String::from_utf8(ran.stdout).unwrap();
        assert!(said.starts_with(is), "{said}");
        is_said(&String::from_utf8(ran.stderr).unwrap());
    }
    mode(0o600);
    assert_eq!(home.turned().unwrap(), "wake = true");
    let gone = home.works(&["--remove"]);
    assert!(gone.starts_with("Waking is off: "), "{gone}");
}

/// Whoever wants bark to stop shall not have to mend something else first. Only the switch changes then.
#[test]
fn waking_is_turned_off_whatever_else_is_wrong() {
    type Break = fn(&Home);
    let cases: [(&str, Break); 5] = [
        ("another server", |home| {
            home.keep(&stdio("/usr/bin/other", "[]", "null"), true);
            home.write("[mcp_servers.bark]\ncommand = \"/usr/bin/other\"\nargs = []\n");
        }),
        ("a bark at another place", |home| {
            home.keep(&stdio("/old/bark", "[\"mcp\"]", "null"), true)
        }),
        ("a Codex that fails", |home| home.write("BROKEN\n")),
        ("no Codex", |home| {
            fs::remove_file(home.path("bin/codex")).unwrap()
        }),
        ("no bark", |home| fs::remove_file(home.bark()).unwrap()),
    ];
    for (case, breaks) in cases {
        for word in [&["--write", "--no-wake"][..], &["--remove"]] {
            if case == "a bark at another place" && word == ["--remove"] {
                // It takes out any bark.
                continue;
            }
            let home = Home::new();
            home.works(&["--write", "--wake"]);
            breaks(&home);
            let (kept, settings, calls) = (home.kept(), home.settings(), home.calls());
            let ran = run(&mut home.command(word));
            let said = String::from_utf8(ran.stdout).unwrap();
            let on =
                fs::read_to_string(home.switch()).is_ok_and(|text| text.contains("wake = true"));
            assert!(!on, "{case}, {word:?}");
            if word == ["--remove"] {
                let deleted = format!("Waking is off: {} is deleted.\n", home.switch().display());
                let why = String::from_utf8(ran.stderr).unwrap();
                // The rest goes as without a switch.
                let (code, rest) = match case {
                    "another server" => {
                        let other = not_barks(&home.path(".codex/config.toml"));
                        (0, format!("bark is not in Codex.\n{other}"))
                    }
                    _ => (1, String::new()),
                };
                assert_eq!(ran.status.code(), Some(code), "{case}: {said}{why}");
                assert_eq!(why.is_empty(), code == 0, "{case}: {why}");
                assert!(!why.contains("so nothing changed\n"), "{case}: {why}");
                assert_eq!(said, deleted + &rest, "{case}");
            } else {
                assert_eq!(ran.status.code(), Some(0), "{case}");
                assert_eq!(said, home.sleeps(), "{case}");
                assert_eq!(home.calls(), calls, "{case}: Codex is not asked");
            }
            assert_eq!((home.kept(), home.settings()), (kept, settings), "{case}");
        }
    }
    let home = Home::new();
    home.works(&["--write", "--wake"]);
    let own = home.path("other/bark-codex");
    copy_program(Path::new(PROGRAM), &own);
    let alone = run(home.program(&own).args(["setup", "--write", "--no-wake"]));
    assert_eq!(said(&alone), home.sleeps());
}

/// With the switch on, it says of the sessions only what it knows: a server that is turned off wakes nobody. And
/// what a yes would cost is said also where the switch is on from before.
#[test]
fn it_says_that_bark_wakes_only_when_its_server_can() {
    let home = Home::new();
    fs::write(home.switch(), "wake = true\n").unwrap();
    let on = format!("Waking is turned on, in {}.", home.switch().display());
    let shown = home.works(&[]);
    assert!(shown.ends_with(&home.will_wake()), "{shown}");
    assert!(home.works(&["--write"]).ends_with(&home.wakes()));
    home.keep(&stdio(&home.bark(), "[\"mcp\"]", "null"), false);
    let off =
        format!("{on} bark's server is turned off in Codex, so new sessions are not woken.\n");
    for args in [&[][..], &["--write"], &["--write", "--wake"]] {
        let said = home.works(args);
        assert!(said.ends_with(&off), "{args:?}: {said}");
    }
    let old = Home::with_old("");
    fs::write(old.switch(), "wake = true\n").unwrap();
    let on = format!("which starts {OLD}.\n\n{}", old.will_wake());
    let shown = old.works(&[]);
    assert!(shown.ends_with(&on), "{shown}");
}

/// Codex may take long to answer, or never does: whoever turns bark off hears at once that it is off.
#[test]
fn it_says_that_waking_is_off_before_codex_has_answered() {
    let waits = "if [ -e \"$HOME/slow\" ]; then sleep 5; echo > \"$HOME/answered\"; fi\n";
    let home = Home::with_codex(&CODEX.replacen('\n', &format!("\n{waits}"), 1));
    home.works(&["--write", "--wake"]);
    fs::write(home.path("slow"), "").unwrap();
    let mut removes = home.command(&["--remove"]);
    let mut removes = removes.stdout(Stdio::piped()).spawn().unwrap();
    let mut said = String::new();
    let mut output = BufReader::new(removes.stdout.take().unwrap());
    output.read_line(&mut said).unwrap();
    assert!(said.starts_with("Waking is off: "), "{said}");
    assert!(!home.path("answered").exists(), "only after Codex");
    fs::remove_file(home.path("slow")).unwrap();
    output.read_to_string(&mut said).unwrap();
    assert!(removes.wait().unwrap().success(), "{said}");
}

/// On a full disk nothing can be written, but a file can be emptied. That is off as well, and it stays so. Without a
/// file nobody would have said anything, and the next setup would turn it on.
#[test]
fn waking_is_turned_off_and_stays_off_also_where_nothing_can_be_written() {
    let home = Home::new();
    let full = || {
        let off = home.command(&["--write", "--no-wake"]);
        // No file may get any longer.
        let mut full = home.program("sh");
        full.args(["-c", "trap '' XFSZ; ulimit -f 0; exec \"$0\" \"$@\""]);
        full.arg(off.get_program()).args(off.get_args());
        run(&mut full)
    };
    let empty = format!(
        "bark does not wake a Codex session: {} does not say whether it may.\n",
        home.switch().display()
    );
    // Also where there was no file yet.
    for from in [&["--write"][..], &["--remove"]] {
        home.works(from);
        assert_eq!(said(&full()), empty, "{from:?}");
        assert_eq!(home.turned().unwrap(), "", "{from:?}");
        assert!(home.works(&["--write"]).ends_with(&empty));
        assert_eq!(home.turned().unwrap(), "", "{from:?}");
        home.works(&["--write", "--wake"]);
    }
    // What is off already stays as it is.
    home.works(&["--write", "--no-wake"]);
    assert_eq!(said(&full()), home.sleeps());
    assert_eq!(home.turned().unwrap(), "wake = false");
    // One that cannot be emptied either is deleted. That does not last, and it says so.
    home.works(&["--write", "--wake"]);
    fs::set_permissions(home.switch(), Permissions::from_mode(0o400)).unwrap();
    let why = why(&full());
    assert!(
        why.starts_with("bark: waking is off, but bark could not keep that: cannot write "),
        "{why}"
    );
    assert_eq!(home.turned(), None);
    let names = fs::read_dir(home.path(".codex")).unwrap();
    let mut names = names.map(|it| it.unwrap().file_name().into_string().unwrap());
    assert!(!names.any(|name| name.contains("new")));
}

/// Somebody may write the file while Codex adds the server.
#[test]
fn a_switch_that_became_somebodys_meanwhile_stays() {
    let theirs = "wake = false\nzebra = 1\n";
    let writes =
        "\"mcp add\")\n    printf 'wake = false\\nzebra = 1\\n' > \"$CODEX_HOME/bark.toml\"\n";
    let home = Home::with_codex(&CODEX.replace("\"mcp add\")\n", writes));
    let ran = run(&mut home.command(&["--write", "--wake"]));
    let text = |text: Vec<u8>| String::from_utf8(text).unwrap();
    let (said, why) = (text(ran.stdout), text(ran.stderr));
    assert_eq!(ran.status.code(), Some(1), "{said}{why}");
    assert_eq!(fs::read_to_string(home.switch()).unwrap(), theirs);
    let named = format!("{} holds more than bark writes", home.switch().display());
    assert!(said.starts_with("bark is in Codex now"), "{said}");
    assert!(why.contains(&format!("{named}, so it stays")), "{why}");
}

/// Somebody may turn waking off while Codex adds the server, in another window. They have said it, and whoever adds
/// bark has not said anything about it.
#[test]
fn what_somebody_says_about_waking_meanwhile_stays() {
    for (says, turned) in [
        ("wake = false\\n", "wake = false"),
        ("zebra = 1\\n", "zebra = 1"),
    ] {
        let writes = format!("\"mcp add\")\n    printf '{says}' > \"$CODEX_HOME/bark.toml\"\n");
        let home = Home::with_codex(&CODEX.replace("\"mcp add\")\n", &writes));
        let said = home.works(&["--write"]);
        assert!(said.contains("bark is in Codex now"), "{said}");
        assert!(
            said.contains("bark does not wake a Codex session: "),
            "{said}"
        );
        assert_eq!(home.turned().unwrap(), turned);
    }
}

/// The server and the switch are two changes, and the second one may fail: then both are said.
#[test]
fn a_switch_that_cannot_be_changed_is_said_with_what_was_done() {
    // This Codex keeps its server somewhere else, so only the switch lies in the folder that is closed.
    let usual = r#"[ -n "$CODEX_HOME" ] || CODEX_HOME=$HOME/.codex"#;
    assert!(CODEX.contains(usual));
    let home = Home::with_codex(&CODEX.replace(usual, "CODEX_HOME=$HOME/other"));
    let place = home.path("closed");
    let switch = place.join("bark.toml");
    fs::create_dir(&place).unwrap();
    let runs = |args: &[&str], closed: bool| {
        let mode = if closed { 0o500 } else { 0o700 };
        fs::set_permissions(&place, Permissions::from_mode(mode)).unwrap();
        let ran = run(home.command(args).env("CODEX_HOME", &place));
        fs::set_permissions(&place, Permissions::from_mode(0o700)).unwrap();
        let text = |text| String::from_utf8(text).unwrap();
        (ran.status.code(), text(ran.stdout), text(ran.stderr))
    };
    let cannot = |what: &str| format!("bark: cannot {what} {}: ", switch.display());
    for (args, does) in [
        (&["--write"][..], "bark is in Codex now"),
        (&["--write", "--wake"], "bark is already in Codex"),
    ] {
        let (code, said, why) = runs(args, true);
        assert_eq!(code, Some(1), "{said}{why}");
        assert!(said.contains(does), "{said}");
        assert!(
            said.contains("bark does not wake a Codex session"),
            "{said}"
        );
        assert!(!said.contains("started again for that"), "{said}");
        assert!(why.starts_with(&cannot("write")), "{why}");
        assert!(!why.contains("still"), "it was not on: {why}");
    }

    // The file itself can be written, also where no other can take its place.
    fs::write(&switch, "wake = true\n").unwrap();
    let (code, said, why) = runs(&["--write", "--no-wake"], true);
    assert_eq!((code, why.as_str()), (Some(0), ""), "{said}");
    let text = fs::read_to_string(&switch).unwrap();
    assert!(
        text.starts_with("# ") && text.ends_with("\nwake = false\n"),
        "{text:?}"
    );
    fs::write(&switch, "wake = true\n").unwrap();
    fs::set_permissions(&switch, Permissions::from_mode(0o400)).unwrap();
    let (code, said, why) = runs(&["--write", "--no-wake"], true);
    assert_eq!((code, said.as_str()), (Some(1), ""));
    assert!(why.starts_with(&cannot("write")), "{why}");
    assert!(why.ends_with(". Waking is still on\n"), "{why}");
    // Codex takes a server out only where the file here has bark's.
    fs::write(place.join("config.toml"), entry(OLD, "")).unwrap();
    let (code, said, why) = runs(&["--remove"], true);
    assert_eq!(code, Some(1), "{said}{why}");
    assert!(said.contains("bark is no longer in Codex"), "{said}");
    assert!(why.starts_with(&cannot("delete")), "{why}");
    assert!(why.ends_with(". Waking is still on\n"), "{why}");
    assert!(switch.exists());

    // It is off already, so there is nothing that it cannot do.
    fs::set_permissions(&switch, Permissions::from_mode(0o600)).unwrap();
    fs::write(&switch, "wake = false\n").unwrap();
    let (code, said, why) = runs(&["--write", "--no-wake"], true);
    assert_eq!((code, why.as_str()), (Some(0), ""));
    assert!(
        said.starts_with("bark does not wake a Codex session"),
        "{said}"
    );
    let (code, said, why) = runs(&["--remove"], true);
    assert_eq!((code, why.as_str()), (Some(0), ""));
    assert!(said.contains("Your no to waking stays in "), "{said}");
}

/// bark does not show what is said with 4, which is for a computer where nothing of bark was and nothing stays.
#[test]
fn without_codex_the_switch_is_not_passed_over() {
    let home = Home::new();
    fs::remove_file(home.path("bin/codex")).unwrap();
    let switch = home.switch();
    let place = home.path(".codex");
    let removes = |closed: bool| {
        let mode = if closed { 0o500 } else { 0o700 };
        fs::set_permissions(&place, Permissions::from_mode(mode)).unwrap();
        let ran = run(&mut home.command(&["--remove"]));
        fs::set_permissions(&place, Permissions::from_mode(0o700)).unwrap();
        let text = |text| String::from_utf8(text).unwrap();
        (ran.status.code(), text(ran.stdout), text(ran.stderr))
    };
    assert_eq!(removes(false).0, Some(4));

    fs::write(&switch, "wake = true\n").unwrap();
    let (code, said, why) = removes(true);
    assert_eq!(code, Some(1), "{said}{why}");
    assert!(why.ends_with(". Waking is still on\n"), "{why}");
    let (code, said, why) = removes(false);
    assert_eq!((code, why.as_str()), (Some(0), ""));
    let deleted = format!("Waking is off: {} is deleted.\n", switch.display());
    assert!(said.starts_with(&deleted), "{said}");
    assert_eq!(removes(false).0, Some(4));

    fs::write(&switch, "wake = true\nzebra = 1\n").unwrap();
    let (code, said, why) = removes(false);
    assert_eq!((code, why.as_str()), (Some(0), ""));
    assert!(said.contains("so it stays"), "{said}");
}

/// A session asks for it at any time, and must not find half of it.
#[test]
fn another_file_takes_the_place_of_the_switch() {
    let home = Home::new();
    home.works(&["--write", "--wake"]);
    let before = home.path("before");
    fs::hard_link(home.switch(), &before).unwrap();
    home.works(&["--write", "--no-wake"]);
    assert!(
        fs::read_to_string(&before)
            .unwrap()
            .ends_with("wake = true\n")
    );
    assert!(
        fs::read_to_string(home.switch())
            .unwrap()
            .ends_with("wake = false\n")
    );
}
