//! `bark-agy setup`, against a home and an `agy` of its own. Never against the real ones.

use std::fs;
use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _, symlink};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use bark_testkit::process::{copy_program, run, run_stopped_when, write_program};
use serde_json::{Value, json};
use tempfile::TempDir;

const PROGRAM: &str = env!("CARGO_BIN_EXE_bark-agy");

/// `agy mcp add` and `agy mcp remove`, as Antigravity 1.6.4 does them: it keeps the other servers and the rest of
/// the file, writes all of it again with the names in order, and puts a file where a link was. It notes how it
/// was called. It knows only a file as Antigravity itself writes it, and says so about any other.
///
/// No test here gives it a command with a `"` or a backslash in it, a file with more than `mcpServers`, or a
/// second `remove`. Those were compared by hand with Antigravity 1.6.4, in 25 runs from 5 files: the same file,
/// the same words and the same exit code each time. So it stays as long as it is.
const AGY: &str = r#"#!/bin/sh
printf '%s|%s|%s\n' "$PWD" "$*" "$AGY_CLI_DISABLE_AUTO_UPDATE" >> "$HOME/calls"
[ -z "$AGY_FAILS" ] || { printf 'Error: %b\n' "$AGY_FAILS" >&2; exit 1; }
file=$HOME/.gemini/config/mcp_config.json
[ "$1" = mcp ] || exit 2
what=$2 name=$3 entry=
case "$what" in
add)
    [ "$4" = -- ] && [ $# = 6 ] || { echo "stand-in: only \`mcp add NAME -- COMMAND ARGUMENT\`" >&2; exit 3; }
    command=$(printf '%s' "$5" | sed 's/\\/\\\\/g; s/"/\\"/g')
    entry=$(printf '    "%s": {\n      "args": [\n        "%s"\n      ],\n      "command": "%s",\n      "disabled": false\n    }' "$name" "$6" "$command")
    ;;
remove) ;;
*) exit 2 ;;
esac
[ -n "$AGY_DOES_NOTHING" ] || {
    [ -s "$file" ] || {
        [ "$what" = add ] || { echo "Error: MCP server \"$name\" not found" >&2; exit 1; }
        mkdir -p "$HOME/.gemini/config"
        rm -f "$file"
        (umask 077; printf '{\n  "mcpServers": {}\n}\n' > "$file")
    }
    what=$what name=$name entry=$entry LC_ALL=C awk '
        state == 0 && /^  "mcpServers": \{\},?$/ { comma = ($0 ~ /,$/) ? "," : ""; state = 2; next }
        state == 0 && /^  "mcpServers": \{$/ { state = 1; next }
        state == 0 { head = head $0 "\n"; next }
        state == 1 && !inside && /^  \},?$/ { comma = ($0 ~ /,$/) ? "," : ""; state = 2; next }
        state == 1 && !inside && /^    "[^"]*": \{/ {
            key = $0; sub(/^    "/, "", key); sub(/": \{.*$/, "", key)
            names[++n] = key; line = $0
            inside = ($0 !~ /\{\},?$/)
            if (!inside) sub(/,$/, "", line)
            block[key] = line; next
        }
        state == 1 && inside {
            line = $0
            if ($0 ~ /^    \},?$/) { inside = 0; sub(/,$/, "", line) }
            block[key] = block[key] "\n" line; next
        }
        state == 1 { odd = 1 }
        state == 2 { tail = tail $0 "\n" }
        END {
            if (state != 2 || odd) exit 3
            name = ENVIRON["name"]
            if (ENVIRON["what"] == "remove") {
                if (!(name in block)) exit 4
                delete block[name]
            } else {
                if (!(name in block)) names[++n] = name
                block[name] = ENVIRON["entry"]
            }
            for (i = 1; i <= n; i++) if (names[i] in block) kept[++m] = names[i]
            for (i = 2; i <= m; i++) {
                it = kept[i]
                for (j = i - 1; j >= 1 && (kept[j] "") > (it ""); j--) kept[j + 1] = kept[j]
                kept[j + 1] = it
            }
            printf "%s", head
            if (m == 0) print "  \"mcpServers\": {}" comma
            else {
                print "  \"mcpServers\": {"
                for (i = 1; i <= m; i++) print block[kept[i]] (i < m ? "," : "")
                print "  }" comma
            }
            printf "%s", tail
        }' "$file" > "$file.new"
    case $? in
    0) ;;
    4) rm -f "$file.new"; echo "Error: MCP server \"$name\" not found" >&2; exit 1 ;;
    *) rm -f "$file.new"; echo "stand-in: only a file as Antigravity writes it" >&2; exit 3 ;;
    esac
    chmod 600 "$file.new"
    mv "$file.new" "$file"
}
# What a test has happen while `agy` runs.
[ -z "$AGY_THEN" ] || eval "$AGY_THEN"
[ -z "$AGY_ENDS_BADLY" ] || { echo "Error: late" >&2; exit 1; }
case "$what" in
add) echo "Added MCP server \"$name\" (stdio)" ;;
remove) echo "Removed MCP server \"$name\"" ;;
esac
"#;

/// Without an option, with `--write`, with `--remove`.
const MODES: [&[&str]; 3] = [&[], &["--write"], &["--remove"]];

const NOW: &str = "bark is in Antigravity now. Start windows that are open now again: they do not have bark's \
    tools yet.\n\
    Antigravity asks before the first call of each tool whether it may call it. After its first call, a window is \
    told at each prompt how much mail is unread.\n";
const ALREADY: &str = "bark is already in Antigravity.\n";
/// The last line of what `setup` says with and without `--write`, as long as waking is off.
const NOT_WOKEN: &str = "bark does not wake an Antigravity window: it hears of mail at your next prompt. \
    `bark-agy setup --write --wake` turns waking on.\n";
const NOT: &str = "bark is not in Antigravity.\n";
/// A signed-in window showed it: after `--remove` it still had the tools, and its next prompt came without the line.
const GONE: &str = "bark is no longer in Antigravity. A window that is open now keeps bark's tools until it ends, \
    and is no longer told of mail.\n";
const SERVER_OFF: &str = "Its server is turned off there: `agy mcp enable bark` turns it on.\n";

fn unwoken(said: &str) -> String {
    format!("{said}{NOT_WOKEN}")
}

const OLD: &str = "/old/place/bark";

/// One server as Antigravity writes it, with these lines more.
fn entry(name: &str, command: &str, disabled: bool, more: &str) -> String {
    format!(
        "    \"{name}\": {{\n      \"args\": [\n        \"mcp\"\n      ],\n      \"command\": \"{command}\",\n      \
        \"disabled\": {disabled}{more}\n    }}"
    )
}

/// The whole file, as Antigravity writes it. The entries are in the order of their names.
fn servers(entries: &[String]) -> String {
    match entries {
        [] => "{\n  \"mcpServers\": {}\n}\n".into(),
        _ => format!(
            "{{\n  \"mcpServers\": {{\n{}\n  }}\n}}\n",
            entries.join(",\n")
        ),
    }
}

/// A server of somebody else, with a key that Antigravity does not write itself.
fn zeta() -> String {
    "    \"zeta\": {\n      \"command\": \"/bin/z\",\n      \"foo\": \"bar\"\n    }".into()
}

const ENV: &str = ",\n      \"env\": {\n        \"A\": \"1\"\n      }";

/// As this program writes a file.
fn pretty(value: &Value) -> String {
    format!("{value:#}\n")
}

struct Home {
    root: TempDir,
    /// Whether the settings have the rule for received files already, before setup did anything.
    has_rule: bool,
}

impl Home {
    /// With an `agy`, a bark, and this program next to that bark.
    fn new() -> Self {
        // Without a link in it, as the program names it: on a Mac the folder for temporary files is one.
        let place = std::env::temp_dir().canonicalize().unwrap();
        let home = Self {
            root: tempfile::tempdir_in(place).unwrap(),
            has_rule: true,
        };
        for folder in ["bin", "other"] {
            fs::create_dir(home.path(folder)).unwrap();
        }
        write_program(&home.path("bin/agy"), AGY);
        write_program(&home.path("bin/bark"), "#!/bin/sh\n");
        copy_program(Path::new(PROGRAM), &home.path("bin/bark-agy"));
        home.allows();
        home
    }

    /// The same without anything of Antigravity's, for when it is about what is not there.
    fn bare() -> Self {
        let mut home = Self::new();
        home.has_rule = false;
        home.clear();
        home
    }

    /// With the rule for received files in the settings already, and nothing else. What setup says and does is the same then as
    /// if there were no such rule. The tests about the rule begin without it.
    fn allows(&self) {
        self.sets(&json!({"permissions": {"allow": [self.rule()]}}));
    }

    fn rule(&self) -> String {
        format!(
            "read_file({}/.local/share/bark/files)",
            self.root.path().display()
        )
    }

    fn settings(&self) -> PathBuf {
        self.path(".gemini/antigravity-cli/settings.json")
    }

    fn sets(&self, all: &Value) {
        fs::create_dir_all(self.path(".gemini/antigravity-cli")).unwrap();
        fs::write(self.settings(), pretty(all)).unwrap();
    }

    /// With these servers in Antigravity already.
    fn with(entries: &[String]) -> Self {
        let home = Self::new();
        home.write("mcp_config.json", &servers(entries));
        home
    }

    fn path(&self, name: &str) -> PathBuf {
        self.root.path().join(name)
    }

    fn text(&self, name: &str) -> String {
        self.path(name).into_os_string().into_string().unwrap()
    }

    /// A file of Antigravity.
    fn file(&self, name: &str) -> PathBuf {
        self.path(".gemini/config").join(name)
    }

    fn write(&self, name: &str, text: &str) {
        fs::create_dir_all(self.path(".gemini/config")).unwrap();
        fs::write(self.file(name), text).unwrap();
    }

    fn read(&self, name: &str) -> Option<String> {
        fs::read_to_string(self.file(name)).ok()
    }

    /// The bark that lies next to the program.
    fn bark(&self) -> String {
        self.text("bin/bark")
    }

    /// The entry that it adds.
    fn own(&self) -> String {
        entry("bark", &self.bark(), false, "")
    }

    /// The hook that it writes, for this program in this place.
    fn hook_of(program: &str) -> Value {
        json!({"PreInvocation": [{"type": "command", "command": format!("exec {program} hook"), "timeout": 5}]})
    }

    fn hook(&self) -> Value {
        Self::hook_of(&self.text("bin/bark-agy"))
    }

    /// The file of the hooks with only its own.
    fn hooks(&self) -> String {
        pretty(&json!({"bark": self.hook()}))
    }

    /// How `agy` was called: from where, with what, and whether it was told not to update itself.
    fn calls(&self) -> String {
        fs::read_to_string(self.path("calls")).unwrap_or_default()
    }

    fn added(&self) -> String {
        format!("/|mcp add bark -- {} mcp|1\n", self.bark())
    }

    /// A program that finds this home and this `agy`, and nothing of the real ones.
    fn program(&self, program: &Path) -> Command {
        let path = format!("{}:/usr/bin:/bin", self.path("bin").display());
        let mut command = Command::new(program);
        command
            .env_clear()
            .env("PATH", path)
            .env("HOME", self.root.path())
            // Not the folder of whoever runs the tests: a real window may have its token there.
            .env("BARK_RUNTIME_DIR", self.path("run"))
            .current_dir(self.path("other"));
        command
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut command = self.program(&self.path("bin/bark-agy"));
        command.arg("setup").args(args);
        command
    }

    fn works(&self, args: &[&str]) -> String {
        said(&run(&mut self.command(args)))
    }

    /// What it says about why it did not work.
    fn fails(&self, args: &[&str]) -> String {
        failed(&run(&mut self.command(args)))
    }

    /// As new: nothing of Antigravity's, and no call of `agy`.
    fn clear(&self) {
        let _ = fs::remove_dir_all(self.path(".gemini"));
        let _ = fs::remove_file(self.path("calls"));
        if self.has_rule {
            self.allows();
        }
    }

    /// Makes a file of Antigravity a link to one with this text, and says where that one is.
    fn link(&self, name: &str, text: &str) -> PathBuf {
        let kept = self.path("other/kept.json");
        fs::write(&kept, text).unwrap();
        fs::create_dir_all(self.path(".gemini/config")).unwrap();
        symlink(&kept, self.file(name)).unwrap();
        kept
    }

    /// It does not do it and says why. Nothing changed, and `agy` was not called.
    #[track_caller]
    fn refuses(&self, args: &[&str], why: &str) {
        let before = self.all();
        assert_eq!(self.fails(args), format!("bark: {why}\n"), "{args:?}");
        assert_eq!(self.all(), before, "{args:?}");
    }

    /// The plan that it shows without an option, which changes nothing and does not call `agy`.
    #[track_caller]
    fn shows(&self) -> String {
        let before = self.all();
        let shown = self.works(&[]);
        assert_eq!(self.all(), before);
        shown
    }

    /// What it says without an option when all is there. It ends with 3 then, so that bark, which asks every
    /// extension, knows that without reading the sentence.
    #[track_caller]
    fn has_all(&self) -> String {
        let before = self.all();
        let ran = run(&mut self.command(&[]));
        assert!(
            ran.status.code() == Some(3) && ran.stderr.is_empty(),
            "{ran:?}"
        );
        assert_eq!(self.all(), before);
        String::from_utf8(ran.stdout).unwrap()
    }

    /// Everything in the home but the programs, also how `agy` was called, to see that nothing changed.
    fn all(&self) -> Vec<(PathBuf, Vec<u8>)> {
        let mut found = Vec::new();
        let mut folders = vec![self.root.path().to_path_buf()];
        while let Some(folder) = folders.pop() {
            for file in fs::read_dir(folder).unwrap() {
                let file = file.unwrap().path();
                if file.is_dir() && !file.is_symlink() {
                    if !file.ends_with("bin") {
                        folders.push(file);
                    }
                } else {
                    found.push((file.clone(), fs::read(&file).unwrap_or_default()));
                }
            }
        }
        found.sort();
        found
    }
}

/// The same program, started with room for only so much memory. Whatever asks for more is told no.
#[cfg(target_os = "linux")]
fn with_memory(asked: &Command, kib: u64) -> Command {
    let mut limited = Command::new("sh");
    limited
        .args(["-c", "ulimit -v \"$0\" && exec \"$@\"", &kib.to_string()])
        .arg(asked.get_program())
        .args(asked.get_args())
        .env_clear()
        .current_dir(asked.get_current_dir().unwrap());
    for (name, value) in asked.get_envs() {
        limited.env(name, value.unwrap());
    }
    limited
}

/// The longest file of Antigravity that is read, and that is written.
const LONGEST: u64 = 64 * 1024 * 1024;

/// A file of so many spaces.
fn spaces(file: &Path, length: u64) {
    use std::io::Read as _;
    let mut written = fs::File::create(file).unwrap();
    std::io::copy(&mut std::io::repeat(b' ').take(length), &mut written).unwrap();
}

#[track_caller]
fn said(ran: &Output) -> String {
    assert!(ran.status.success() && ran.stderr.is_empty(), "{ran:?}");
    String::from_utf8(ran.stdout.clone()).unwrap()
}

#[track_caller]
fn failed(ran: &Output) -> String {
    assert!(
        ran.status.code() == Some(1) && ran.stdout.is_empty(),
        "{ran:?}"
    );
    String::from_utf8(ran.stderr.clone()).unwrap()
}

/// What stops it. Without an option it says the same as when it was asked to change something.
fn refusal(what: &str, then: &str) -> String {
    format!("{what}, so nothing changed: {then}")
}

const NOT_ONE: &str = "its `PreInvocation` is not a list of one hook";
const NO_COMMAND: &str = "its hook is not a command with at most a `timeout`";
const NOT_THIS: &str = "its command is not `exec`, the full path of a `bark-agy`, and `hook`";
const MISSPELLED: &str = "one of its keys is not spelled as Antigravity writes it";
const ADDRESS: &str = "it has an address, which Antigravity uses in place of the command";
const HOME_SIGN: &str =
    "the path in its command has a `~`, which Antigravity takes for the home of its user";
const BY_HAND: &str =
    "take that key out of the file by hand, or give it another name there, and then run this again";

#[test]
fn without_an_option_it_shows_what_it_would_do_and_changes_nothing() {
    let home = Home::new();
    let expected = format!(
        "bark needs a server and a hook in Antigravity. Nothing has changed yet.\n\n\
        The server:\n\nagy mcp add bark -- {bark} mcp\n\n\
        Antigravity keeps it in {servers}.\n\n\
        The hook, in {hooks}:\n\n{hook:#}\n\n{NOT_WOKEN}",
        bark = home.bark(),
        servers = home.file("mcp_config.json").display(),
        hooks = home.file("hooks.json").display(),
        hook = json!({"bark": home.hook()}),
    );
    assert_eq!(home.shows(), expected);
    assert_eq!(home.calls(), "");
}

#[test]
fn write_has_antigravity_add_the_server_and_writes_the_hook() {
    let home = Home::new();
    assert_eq!(home.works(&["--write"]), unwoken(NOW));
    // From a folder that is no project, and with nothing that makes Antigravity update itself.
    assert_eq!(home.calls(), home.added());
    assert_eq!(home.read("mcp_config.json"), Some(servers(&[home.own()])));
    assert_eq!(home.read("hooks.json"), Some(home.hooks()));
    let mode = fs::metadata(home.file("hooks.json")).unwrap().permissions();
    assert_eq!(mode.mode() & 0o777, 0o600);
    // There was nothing to keep a copy of.
    assert_eq!(home.read("hooks.json.before-bark"), None);
}

#[test]
fn an_empty_file_of_the_servers_is_one_without_servers() {
    let home = Home::bare();
    home.write("mcp_config.json", "");
    assert_eq!(home.works(&["--remove"]), NOT);
    assert_eq!(home.works(&["--write"]), unwoken(NOW));
    assert_eq!(home.read("mcp_config.json"), Some(servers(&[home.own()])));
    assert_eq!(home.read("hooks.json"), Some(home.hooks()));
}

/// Somebody may be in the middle of saving their hooks. So it is not taken for a file without hooks, also not when it is
/// empty only by the time that bark writes.
#[test]
fn an_empty_file_of_the_hooks_stops_it() {
    let home = Home::new();
    let file = home.file("hooks.json");
    let empty = format!("{} is empty", file.display());
    let helps = "write `{}` into it or delete it, and then run this again";
    for text in ["", " \n"] {
        home.write("hooks.json", text);
        for args in MODES {
            home.refuses(args, &refusal(&empty, helps));
        }
        assert_eq!(home.calls(), "", "{text:?}");
    }

    home.write("hooks.json", "{}");
    for (change, how_far) in [
        ("--write", "The server is in, the hook is not"),
        ("--remove", "The server is out, the hook is not"),
    ] {
        let mut command = home.command(&[change]);
        command.env("AGY_THEN", format!(": > '{}'", file.display()));
        let why = failed(&run(&mut command));
        assert!(
            why.starts_with(&format!("bark: {empty}. {how_far}: ")),
            "{why}"
        );
        assert_eq!(home.read("hooks.json").as_deref(), Some(""));
        home.write("hooks.json", &home.hooks());
    }
}

#[test]
fn a_second_write_changes_nothing_and_says_so() {
    let home = Home::new();
    home.works(&["--write"]);
    let before = home.all();
    assert_eq!(home.works(&["--write"]), unwoken(ALREADY));
    assert_eq!(home.has_all(), unwoken(ALREADY));
    assert_eq!(home.all(), before);
    assert_eq!(home.calls(), home.added());
}

#[test]
fn remove_takes_both_out_and_keeps_what_is_not_barks() {
    let home = Home::with(&[zeta()]);
    let others = json!({"lint": {"enabled": false, "Stop": [{"command": "./lint.sh"}]}});
    home.write("hooks.json", &pretty(&others));
    home.works(&["--write"]);
    assert_eq!(
        home.read("mcp_config.json"),
        Some(servers(&[home.own(), zeta()]))
    );
    assert_eq!(home.works(&["--remove"]), GONE);
    assert_eq!(home.read("mcp_config.json"), Some(servers(&[zeta()])));
    assert_eq!(home.read("hooks.json"), Some(pretty(&others)));
    assert_eq!(
        home.calls(),
        format!("{}/|mcp remove bark|1\n", home.added())
    );
    // Again, and there is nothing to do.
    assert_eq!(home.works(&["--remove"]), NOT);
    assert_eq!(
        home.calls(),
        format!("{}/|mcp remove bark|1\n", home.added())
    );
}

#[test]
fn remove_needs_no_bark() {
    let home = Home::bare();
    fs::remove_file(home.path("bin/bark")).unwrap();
    let before = home.all();
    assert_eq!(home.works(&["--remove"]), NOT);
    assert_eq!(home.all(), before);
}

#[test]
fn remove_works_when_the_bark_next_to_it_is_gone() {
    let home = Home::new();
    home.works(&["--write"]);
    fs::remove_file(home.path("bin/bark")).unwrap();
    assert_eq!(home.works(&["--remove"]), GONE);
    assert_eq!(home.read("mcp_config.json"), Some(servers(&[])));
    assert_eq!(home.read("hooks.json"), Some("{}\n".into()));
}

#[test]
fn it_keeps_the_other_hooks_in_their_order_and_a_copy_of_the_file_from_before() {
    let home = Home::new();
    let first = "{\"zeta\": {\"Stop\": [{\"command\": \"z\"}]},\n \"alpha\": {\"enabled\": false}}";
    home.write("hooks.json", first);
    fs::set_permissions(home.file("hooks.json"), fs::Permissions::from_mode(0o640)).unwrap();
    home.works(&["--write"]);
    let written = json!({
        "zeta": {"Stop": [{"command": "z"}]},
        "alpha": {"enabled": false},
        "bark": home.hook(),
    });
    assert_eq!(home.read("hooks.json"), Some(pretty(&written)));
    assert_eq!(home.read("hooks.json.before-bark").as_deref(), Some(first));
    for name in ["hooks.json", "hooks.json.before-bark"] {
        let mode = fs::metadata(home.file(name)).unwrap().permissions();
        assert_eq!(mode.mode() & 0o777, 0o640, "{name}");
    }
    // And nothing else lies there.
    let mut there: Vec<_> = fs::read_dir(home.path(".gemini/config")).unwrap().collect();
    there.sort_by_key(|file| file.as_ref().unwrap().file_name());
    let there: Vec<_> = there
        .into_iter()
        .map(|file| file.unwrap().file_name())
        .collect();
    assert_eq!(
        there,
        ["hooks.json", "hooks.json.before-bark", "mcp_config.json"]
    );

    // The copy stays the one from before bark, whatever comes later.
    home.works(&["--remove"]);
    let without = json!({"zeta": {"Stop": [{"command": "z"}]}, "alpha": {"enabled": false}});
    assert_eq!(home.read("hooks.json"), Some(pretty(&without)));
    home.works(&["--write"]);
    assert_eq!(home.read("hooks.json.before-bark").as_deref(), Some(first));

    // The others keep their order also when bark goes out from between them.
    let between = json!({"zeta": {}, "bark": home.hook(), "alpha": {}, "mid": {}});
    home.write("hooks.json", &pretty(&between));
    home.works(&["--remove"]);
    let without = json!({"zeta": {}, "alpha": {}, "mid": {}});
    assert_eq!(home.read("hooks.json"), Some(pretty(&without)));
}

#[test]
fn what_it_writes_first_has_a_name_of_its_own_for_each_run() {
    let home = Home::new();
    home.write("hooks.json", "{\"lint\": {}}");
    // Names that every run would share, and that something else holds.
    for taken in ["hooks.json.bark-new", "hooks.json.before-bark.bark-new"] {
        fs::create_dir(home.file(taken)).unwrap();
    }
    assert_eq!(home.works(&["--write"]), unwoken(NOW));
    let written = json!({"lint": {}, "bark": home.hook()});
    assert_eq!(home.read("hooks.json"), Some(pretty(&written)));
    assert_eq!(
        home.read("hooks.json.before-bark").as_deref(),
        Some("{\"lint\": {}}")
    );

    // The copy gets its name when all of it is written, so nothing is written through what has that name.
    let home = Home::new();
    home.write("hooks.json", "{\"lint\": {}}");
    let elsewhere = home.path("other/elsewhere");
    symlink(&elsewhere, home.file("hooks.json.before-bark")).unwrap();
    assert_eq!(home.works(&["--write"]), unwoken(NOW));
    assert!(!elsewhere.exists());
    assert!(!home.file("hooks.json.before-bark").is_symlink());
    assert_eq!(
        home.read("hooks.json.before-bark").as_deref(),
        Some("{\"lint\": {}}")
    );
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

/// Antigravity's user writes the hooks too. What they save while bark writes stays, and the copy from before is of that.
#[test]
fn what_somebody_saves_while_it_writes_the_hooks_is_not_lost() {
    // Long, so that writing it takes a while on every disk.
    let long = "x".repeat(2_000_000);
    let saved = |change: &str| {
        let home = Home::new();
        home.write("mcp_config.json", &servers(&[home.own()]));
        let mut all = json!({"lint": {}, "long": long});
        if change == "--remove" {
            all["bark"] = home.hook();
        }
        home.write("hooks.json", &pretty(&all));
        all["lint"] = json!({"enabled": false});
        let mut command = home.command(&[change]);
        let ran = saved_during(&mut command, &home.file("hooks.json"), &pretty(&all))?;
        said(&ran);
        Some((home, all))
    };
    for change in ["--write", "--remove"] {
        let (home, theirs) = (0..100)
            .find_map(|_| saved(change))
            .expect("it was always too fast");
        let mut expected = json!({"lint": theirs["lint"], "long": long});
        if change == "--write" {
            expected["bark"] = home.hook();
        }
        // Not with what they hold: that is long.
        let holds = home.read("hooks.json").unwrap();
        assert!(holds == pretty(&expected), "{change}");
        let copy = home.read("hooks.json.before-bark");
        let before = (change == "--write").then(|| pretty(&theirs));
        assert!(copy == before, "{change}: the copy");
    }
}

#[test]
fn it_writes_through_a_link_to_the_file_of_the_hooks() {
    let home = Home::new();
    let first = "{\"lint\": {}}";
    let kept = home.link("hooks.json", first);
    home.works(&["--write"]);
    assert!(home.file("hooks.json").is_symlink());
    let written = json!({"lint": {}, "bark": home.hook()});
    assert_eq!(fs::read_to_string(&kept).unwrap(), pretty(&written));
    // The copy from before lies where the file is, under its name, and not where the link is.
    let copy = fs::read_to_string(home.path("other/kept.json.before-bark"));
    assert_eq!(copy.unwrap(), first);
    assert_eq!(home.read("hooks.json.before-bark"), None);
    assert!(!home.path("other/kept.json.bark-new").exists());
}

#[test]
fn a_link_to_the_file_of_the_servers_stops_it_because_antigravity_would_replace_the_link() {
    let home = Home::new();
    let kept = home.link("mcp_config.json", &servers(&[]));
    let file = home.file("mcp_config.json");
    let what = format!(
        "{} is a link, and `agy mcp add` would put a file of its own in its place",
        file.display()
    );
    let then = format!(
        "run `agy mcp add bark -- {} mcp` yourself if the link may go, or write the server into the file behind \
        the link by hand, and then run this again",
        home.bark()
    );
    // Without an option too: nobody shall say yes to a plan that then fails.
    home.refuses(&[], &refusal(&what, &then));
    home.refuses(&["--write"], &refusal(&what, &then));
    assert!(file.is_symlink());

    // The same for an entry that is there.
    fs::write(kept, servers(&[home.own()])).unwrap();
    let what = format!(
        "{} is a link, and `agy mcp remove` would put a file of its own in its place",
        file.display()
    );
    let then = "run `agy mcp remove bark` yourself if the link may go, or take the server out of the file behind \
        the link by hand, and then run this again";
    home.refuses(&["--remove"], &refusal(&what, then));
    // Nothing of Antigravity's is needed for the hook alone.
    assert_eq!(home.works(&["--write"]), unwoken(NOW));
    assert_eq!(home.calls(), "");
}

#[test]
fn a_server_bark_that_starts_no_bark_is_left_alone() {
    let home = Home::bare();
    let bark = home.bark();
    // One entry with these lines in it.
    let with = |lines: &[&str]| {
        format!(
            "    \"bark\": {{\n      {}\n    }}",
            lines.join(",\n      ")
        )
    };
    let command = format!("\"command\": \"{bark}\"");
    let args = "\"args\": [\n        \"mcp\"\n      ]";
    let others = [
        (
            with(&["\"command\": \"/usr/bin/dog\"", args]),
            "its `command` is another program",
        ),
        (
            with(&[
                &command,
                "\"args\": [\n        \"mcp\",\n        \"x\"\n      ]",
            ]),
            "its `args` are not `mcp` alone",
        ),
        (with(&[&command]), "its `args` are not `mcp` alone"),
        (with(&["\"command\": 5", args]), "it has no `command`"),
        (with(&[args]), "it has no `command`"),
        ("    \"bark\": 5".to_owned(), "it is not an object"),
        // Antigravity goes to an address when there is one, whatever the command is.
        (
            with(&["\"serverUrl\": \"https://example.invalid/mcp\""]),
            ADDRESS,
        ),
        (
            with(&[&command, args, "\"url\": \"https://example.invalid/mcp\""]),
            ADDRESS,
        ),
        (
            with(&[
                &command,
                args,
                "\"serverUrl\": \"https://example.invalid/mcp\"",
            ]),
            ADDRESS,
        ),
        (
            with(&[&command, args, "\"URL\": \"https://example.invalid/mcp\""]),
            ADDRESS,
        ),
        (
            with(&[
                &command,
                args,
                "\"ServerURL\": \"https://example.invalid/mcp\"",
            ]),
            ADDRESS,
        ),
        // And it reads a key in any case of its letters, the last one of them: so this starts a dog.
        (
            with(&[&command, args, "\"Command\": \"/usr/bin/dog\""]),
            MISSPELLED,
        ),
        (
            with(&["\"Command\": \"/usr/bin/dog\"", &command, args]),
            MISSPELLED,
        ),
        (
            with(&[&command, args, "\"Args\": [\n        \"dog\"\n      ]"]),
            MISSPELLED,
        ),
        (
            with(&[&command, args, "\"ARGS\": [\n        \"dog\"\n      ]"]),
            MISSPELLED,
        ),
        (
            with(&[
                &command,
                args,
                "\"arg\u{17f}\": [\n        \"dog\"\n      ]",
            ]),
            MISSPELLED,
        ),
        (with(&[&command, args, "\"Disabled\": true"]), MISSPELLED),
        (with(&[&command, args, "\"Env\": {}"]), MISSPELLED),
        (with(&["\"COMMAND\": \"/usr/bin/bark\"", args]), MISSPELLED),
        // Antigravity leaves out an entry with one of these, and keeps the others.
        (
            with(&[&command, args, "\"disabled\": \"no\""]),
            "its `disabled` is not true or false",
        ),
        (
            with(&[&command, args, "\"env\": 5"]),
            "its `env` is not an object",
        ),
        (
            with(&[
                &command,
                args,
                "\"env\": {\n        \"PORT\": 8080\n      }",
            ]),
            "a value in its `env` is not a text",
        ),
    ];
    for (other, why) in others {
        home.clear();
        home.write("mcp_config.json", &servers(std::slice::from_ref(&other)));
        let file = home.file("mcp_config.json");
        let what = format!(
            "the server `bark` in {} is not bark's ({why})",
            file.display()
        );
        let then = "give it another name there or take it out by hand, and then run this again";
        home.refuses(&[], &refusal(&what, then));
        home.refuses(&["--write"], &refusal(&what, then));
        // `--remove` takes out only a bark, and says what stays.
        let before = home.all();
        let stays = format!(
            "{NOT}The server `bark` in {} is not bark's ({why}) and stays: take it out by hand if it shall go.\n",
            file.display()
        );
        assert_eq!(home.works(&["--remove"]), stays, "{other}");
        assert_eq!(home.all(), before, "{other}");
        assert_eq!(home.calls(), "", "{other}");
    }

    // bark's own hook goes all the same.
    home.write(
        "hooks.json",
        &pretty(&json!({"lint": {}, "bark": home.hook()})),
    );
    let said = home.works(&["--remove"]);
    assert!(
        said.starts_with(GONE) && said.contains(") and stays: "),
        "{said}"
    );
    assert_eq!(home.read("hooks.json"), Some(pretty(&json!({"lint": {}}))));
    assert_eq!(home.calls(), "");
}

#[test]
fn the_entry_of_another_bark_is_replaced_when_it_has_nothing_more() {
    // The second one as somebody types it by hand.
    let typed = "    \"bark\": {\n      \"command\": \"bark\",\n      \"args\": [\n        \"mcp\"\n      ]\n    }";
    let olds = [
        (entry("bark", OLD, false, ""), "another bark"),
        (typed.into(), "a bark without a full path"),
    ];
    let home = Home::new();
    for (old, starts) in olds {
        home.clear();
        home.write("mcp_config.json", &servers(&[old.clone(), zeta()]));
        let plan = home.shows();
        let replaces = format!(
            "Antigravity keeps it in {}.\n\
            It would replace the server `bark` that is there now, which starts {starts}.\n\n",
            home.file("mcp_config.json").display()
        );
        assert!(plan.contains(&replaces), "{plan}");
        // Not what the file says, which anybody could have written.
        assert!(!plan.contains(OLD), "{plan}");
        let replaced =
            format!("It replaced the server `bark` that was there, which started {starts}.\n");
        assert_eq!(
            home.works(&["--write"]),
            format!("{NOW}{replaced}{NOT_WOKEN}")
        );
        assert_eq!(home.calls(), home.added());
        assert_eq!(
            home.read("mcp_config.json"),
            Some(servers(&[home.own(), zeta()]))
        );

        // With a hook that it replaces too, it says both.
        home.clear();
        home.write("mcp_config.json", &servers(&[old.clone(), zeta()]));
        let hook = Home::hook_of("/old/place/bark-agy");
        home.write("hooks.json", &pretty(&json!({"bark": hook})));
        let hook = "It replaced a hook of bark for this program in another place that was there.\n";
        assert_eq!(
            home.works(&["--write"]),
            format!("{NOW}{replaced}{hook}{NOT_WOKEN}")
        );

        // And `--remove` takes such a one out, with nothing to say about it.
        home.clear();
        home.write("mcp_config.json", &servers(&[old, zeta()]));
        assert_eq!(home.works(&["--remove"]), GONE);
        assert_eq!(home.read("mcp_config.json"), Some(servers(&[zeta()])));
    }
}

#[test]
fn the_entry_of_another_bark_stays_when_somebody_set_more_for_it_and_remove_takes_it_out() {
    let unknown = "something that this program does not know";
    let cases = [
        (entry("bark", OLD, false, ENV), "`env`".to_owned()),
        (entry("bark", OLD, true, ""), "`disabled`".into()),
        (entry("bark", OLD, true, ENV), "`disabled` and `env`".into()),
        (
            entry("bark", OLD, false, ",\n      \"\\u001b[31mcwd\": \"/tmp\""),
            unknown.into(),
        ),
        (
            entry("bark", OLD, false, &format!("{ENV},\n      \"timeout\": 3")),
            format!("`env` and {unknown}"),
        ),
        (
            entry("bark", OLD, false, ",\n      \"Cwd\": \"/tmp\""),
            unknown.into(),
        ),
    ];
    let home = Home::new();
    for (old, more) in cases {
        home.clear();
        home.write("mcp_config.json", &servers(std::slice::from_ref(&old)));
        let what = format!(
            "the server `bark` in {} starts another bark and has {more}, which `agy mcp add` would not keep",
            home.file("mcp_config.json").display()
        );
        let then = "`bark setup agy --remove` takes it out";
        home.refuses(&[], &refusal(&what, then));
        home.refuses(&["--write"], &refusal(&what, then));
        assert_eq!(home.calls(), "", "{old}");
        // Somebody who wants it gone gets it gone, and hears what went with it.
        let gone = format!("{GONE}The server had {more}, which bark does not write.\n");
        assert_eq!(home.works(&["--remove"]), gone, "{old}");
        assert_eq!(home.read("mcp_config.json"), Some(servers(&[])), "{old}");
    }
}

#[test]
fn its_own_entry_stays_as_it_is_with_whatever_somebody_set_for_it() {
    let home = Home::new();
    let own = entry("bark", &home.bark(), false, ENV);
    home.write("mcp_config.json", &servers(std::slice::from_ref(&own)));
    // It shows only what is still to do.
    let there = format!(
        "yet.\n\nThe server is there already, in {}.\n\nThe hook, in ",
        home.file("mcp_config.json").display()
    );
    let plan = home.shows();
    assert!(plan.contains(&there), "{plan}");
    assert_eq!(home.works(&["--write"]), unwoken(NOW));
    assert_eq!(home.calls(), "");
    assert_eq!(home.read("mcp_config.json"), Some(servers(&[own])));

    home.write("mcp_config.json", &servers(&[]));
    let there = format!(
        "\n\nThe hook is there already, in {}.\n\n{NOT_WOKEN}",
        home.file("hooks.json").display()
    );
    let plan = home.shows();
    assert!(plan.ends_with(&there), "{plan}");
}

/// Antigravity leaves out an entry over a value of the wrong kind in many of its keys, and which those are changes
/// with its versions.
#[test]
fn of_its_own_entry_with_keys_that_it_does_not_check_it_promises_nothing() {
    let home = Home::new();
    let check = "which setup does not check. `agy mcp list` shows whether Antigravity takes it.\n";
    let many: String = (1..=7)
        .map(|number| format!(",\n      \"k{number}\": 1"))
        .collect();
    let long = format!(",\n      \"{}\": 1", "k".repeat(41));
    let cases = [
        (",\n      \"cwd\": 5".to_owned(), "`cwd`"),
        (
            ",\n      \"cwd\": \"/SECRET\",\n      \"headers\": {\n        \"SECRET\": \"1\"\n      }"
                .into(),
            "`cwd`, `headers`",
        ),
        // Of an entry of bark's own, a key is named if it is a plain word. No other word from the file is.
        (
            ",\n      \"\\u001b[31mSECRET\": 1,\n      \"time_out-2\": 1,\n      \"SECRET b\": 1".into(),
            "a key that is no plain word, `time_out-2`",
        ),
        (long, "a key that is no plain word"),
        (many, "`k1`, `k2`, `k3`, `k4`, `k5` and 2 more"),
        // What it does check is not among them.
        (format!("{ENV},\n      \"cwd\": \"/tmp\""), "`cwd`"),
    ];
    for (more, keys) in cases {
        home.clear();
        let own = entry("bark", &home.bark(), false, &more);
        home.write("mcp_config.json", &servers(&[own.clone(), zeta()]));
        let there = format!(
            "yet.\n\nThe server is there already, in {}, with {keys}, {check}\nThe hook, in ",
            home.file("mcp_config.json").display()
        );
        let plan = home.shows();
        assert!(plan.contains(&there), "{plan}");
        let server = format!("bark's server is there, with {keys}, {check}");
        let written = home.works(&["--write"]);
        assert_eq!(
            written,
            format!("bark's hook is in Antigravity now.\n{server}{NOT_WOKEN}")
        );
        assert_eq!(home.read("hooks.json"), Some(home.hooks()));
        assert_eq!(home.works(&["--write"]), unwoken(&server));
        assert_eq!(home.has_all(), unwoken(&server));
        assert!(!format!("{plan}{written}").contains("SECRET"), "{plan}");
        assert_eq!(home.calls(), "");
        assert_eq!(home.read("mcp_config.json"), Some(servers(&[own, zeta()])));
    }

    // What somebody turned off is said as ever, and `--remove` takes such an entry out.
    home.clear();
    let off = entry("bark", &home.bark(), true, ",\n      \"cwd\": 5");
    home.write("mcp_config.json", &servers(&[off]));
    home.write("hooks.json", &home.hooks());
    let server = format!("bark's server is there, with `cwd`, {check}{SERVER_OFF}");
    assert_eq!(home.has_all(), unwoken(&server));
    assert_eq!(home.works(&["--write"]), unwoken(&server));
    let gone = format!(
        "{GONE}The server had `disabled` and something that this program does not know, which bark does not \
        write.\n"
    );
    assert_eq!(home.works(&["--remove"]), gone);
    assert_eq!(home.read("mcp_config.json"), Some(servers(&[])));
}

#[test]
fn a_server_that_is_turned_off_stays_off_and_it_says_so() {
    let home = Home::new();
    let off = entry("bark", &home.bark(), true, "");
    home.write("mcp_config.json", &servers(std::slice::from_ref(&off)));
    let plan = home.works(&[]);
    assert!(
        plan.ends_with(&format!("\n}}\n\n{SERVER_OFF}\n{NOT_WOKEN}")),
        "{plan}"
    );
    assert_eq!(
        home.works(&["--write"]),
        format!("{NOW}{SERVER_OFF}{NOT_WOKEN}")
    );
    assert_eq!(
        home.works(&["--write"]),
        format!("{ALREADY}{SERVER_OFF}{NOT_WOKEN}")
    );
    // Also when somebody turned it off: setup would not turn it on.
    assert_eq!(home.has_all(), format!("{ALREADY}{SERVER_OFF}{NOT_WOKEN}"));
    assert_eq!(home.calls(), "");
    assert_eq!(home.read("mcp_config.json"), Some(servers(&[off])));
}

#[test]
fn a_hook_that_is_turned_off_stays_off_and_it_says_so() {
    let home = Home::new();
    let mut off = home.hook();
    off["enabled"] = false.into();
    home.write("hooks.json", &pretty(&json!({"bark": off})));
    let hook_off = format!(
        "Its hook is turned off there: `enabled` is false for it in {}.\n",
        home.file("hooks.json").display()
    );
    assert_eq!(
        home.works(&["--write"]),
        format!("{NOW}{hook_off}{NOT_WOKEN}")
    );
    assert_eq!(home.has_all(), format!("{ALREADY}{hook_off}{NOT_WOKEN}"));
    assert_eq!(home.read("hooks.json"), Some(pretty(&json!({"bark": off}))));

    // Also when the program is in another place now.
    let mut old = Home::hook_of("/old/place/bark-agy");
    old["enabled"] = false.into();
    home.write("hooks.json", &pretty(&json!({"bark": old})));
    let replaced = "It replaced a hook of bark for this program in another place that was there.\n";
    assert_eq!(
        home.works(&["--write"]),
        format!("{NOW}{replaced}{hook_off}{NOT_WOKEN}")
    );
    assert_eq!(home.read("hooks.json"), Some(pretty(&json!({"bark": off}))));
    assert_eq!(home.works(&["--remove"]), GONE);
    assert_eq!(home.read("hooks.json"), Some("{}\n".into()));
}

#[test]
fn a_hook_of_bark_that_is_not_as_it_writes_it_now_is_replaced_and_it_says_so() {
    let home = Home::new();
    let here = format!("exec {} hook", home.text("bin/bark-agy"));
    let place = "for this program in another place";
    let timeout = "with another `timeout`";
    let both = "for this program in another place and with another `timeout`";
    for (old, why) in [
        // One without a `timeout` has the one of Antigravity, which is another.
        (json!({"command": "exec /old/place/bark-agy hook"}), both),
        (
            json!({"command": "exec /old/place/bark-agy hook", "timeout": 30}),
            both,
        ),
        (
            json!({"command": "exec '/old/it'\\''s here/bark-agy' hook", "timeout": 5}),
            place,
        ),
        // Somebody gave it more time, or less.
        (
            json!({"command": here, "type": "command", "timeout": 30}),
            timeout,
        ),
        (json!({"command": here, "type": "command"}), timeout),
        (json!({"command": here, "timeout": 5}), "in another form"),
    ] {
        home.clear();
        let old = json!({"PreInvocation": [old]});
        home.write("hooks.json", &pretty(&json!({"bark": old, "lint": {}})));
        let plan = home.shows();
        let replaces = format!(
            "\n}}\n\nIt would replace a hook of bark {why} that is there now.\n\n{NOT_WOKEN}"
        );
        assert!(plan.ends_with(&replaces), "{plan}");
        let replaced =
            format!("{NOW}It replaced a hook of bark {why} that was there.\n{NOT_WOKEN}");
        assert_eq!(home.works(&["--write"]), replaced);
        let written = json!({"bark": home.hook(), "lint": {}});
        assert_eq!(home.read("hooks.json"), Some(pretty(&written)));
        // It was bark's already.
        assert_eq!(home.read("hooks.json.before-bark"), None);
    }
}

#[test]
fn something_else_under_the_name_bark_among_the_hooks_is_left_alone() {
    let own = "exec /old/place/bark-agy hook";
    let others = [
        (json!(5), "it is not an object"),
        (json!({}), NOT_ONE),
        (
            json!({"enabled": "no", "PreInvocation": [{"command": own}]}),
            "its `enabled` is not true or false",
        ),
        (
            json!({"PreInvocation": [{"command": own}], "Stop": []}),
            "it has more than `enabled` and `PreInvocation`",
        ),
        (
            json!({"PreInvocation": [{"command": own}, {"command": own}]}),
            NOT_ONE,
        ),
        (json!({"PreInvocation": []}), NOT_ONE),
        (json!({"PreInvocation": {"command": own}}), NOT_ONE),
        (
            json!({"PreInvocation": [{"command": own, "matcher": "*"}]}),
            NO_COMMAND,
        ),
        (
            json!({"PreInvocation": [{"command": own, "type": "prompt"}]}),
            NO_COMMAND,
        ),
        (
            json!({"PreInvocation": [{"command": own, "timeout": "5"}]}),
            NO_COMMAND,
        ),
        (json!({"PreInvocation": ["x"]}), NO_COMMAND),
        (
            json!({"PreInvocation": [{"command": format!("{own} --more")}]}),
            NOT_THIS,
        ),
        (
            json!({"PreInvocation": [{"command": format!("date; {own}")}]}),
            NOT_THIS,
        ),
        (
            json!({"PreInvocation": [{"command": "exec /old/place/bark hook"}]}),
            NOT_THIS,
        ),
        (
            json!({"PreInvocation": [{"command": "exec /old/pl ace/bark-agy hook"}]}),
            NOT_THIS,
        ),
        (
            json!({"PreInvocation": [{"command": "exec bark-agy hook"}]}),
            NOT_THIS,
        ),
        (
            json!({"PreInvocation": [{"command": "exec ~/bin/bark-agy hook"}]}),
            NOT_THIS,
        ),
        (json!({"PreInvocation": [{"command": 5}]}), NOT_THIS),
        // The shell that Antigravity starts for it may stay, and then the hook does not find its window.
        (
            json!({"PreInvocation": [{"command": "/old/place/bark-agy hook"}]}),
            NOT_THIS,
        ),
        (
            json!({"PreInvocation": [{"command": "exec  /old/place/bark-agy hook"}]}),
            NOT_THIS,
        ),
        (json!({"PreInvocation": [{"timeout": 5}]}), NOT_THIS),
        (
            json!({"PreInvocation": [{"command": "exec '/old/a~b/bark-agy' hook"}]}),
            HOME_SIGN,
        ),
    ];
    let home = Home::bare();
    for (other, why) in others {
        home.clear();
        home.write("hooks.json", &pretty(&json!({"bark": other})));
        // The file, the key, and what somebody does by hand: bark has no way out of this itself.
        let what = format!(
            "the key `bark` in {} holds something that bark did not write ({why})",
            home.file("hooks.json").display()
        );
        home.refuses(&[], &refusal(&what, BY_HAND));
        home.refuses(&["--write"], &refusal(&what, BY_HAND));
        // `--remove` takes out only what is bark's, and says what stays.
        let before = home.all();
        let stays = format!(
            "{NOT}The{} and stays: take it out by hand if it shall go.\n",
            &what[3..]
        );
        assert_eq!(home.works(&["--remove"]), stays, "{other}");
        assert_eq!(home.all(), before, "{other}");
        assert_eq!(home.calls(), "", "{other}");
    }

    // bark's own server goes all the same.
    let foreign = pretty(&json!({"bark": {"Stop": []}, "lint": {}}));
    let stays = format!(
        "The key `bark` in {} holds something that bark did not write (it has more than `enabled` and \
        `PreInvocation`) and stays: take it out by hand if it shall go.\n",
        home.file("hooks.json").display()
    );
    home.clear();
    home.write("mcp_config.json", &servers(&[home.own(), zeta()]));
    home.write("hooks.json", &foreign);
    assert_eq!(home.works(&["--remove"]), format!("{GONE}{stays}"));
    assert_eq!(home.read("mcp_config.json"), Some(servers(&[zeta()])));
    assert_eq!(home.read("hooks.json"), Some(foreign.clone()));
    assert_eq!(home.read("hooks.json.before-bark"), None);
    assert_eq!(home.calls(), "/|mcp remove bark|1\n");

    // And when neither is bark's, both stay.
    home.clear();
    home.write("mcp_config.json", &servers(&["    \"bark\": 5".to_owned()]));
    home.write("hooks.json", &foreign);
    let before = home.all();
    let server = format!(
        "The server `bark` in {} is not bark's (it is not an object) and stays: take it out by hand if it shall \
        go.\n",
        home.file("mcp_config.json").display()
    );
    assert_eq!(home.works(&["--remove"]), format!("{NOT}{server}{stays}"));
    assert_eq!(home.all(), before);
    assert_eq!(home.calls(), "");
}

#[test]
fn a_file_that_it_cannot_read_stops_it_before_anything_changes() {
    let home = Home::new();
    for (name, text) in [
        ("mcp_config.json", "{\"mcpServers\": {"),
        ("mcp_config.json", "[]"),
        ("hooks.json", "{\"bark\": "),
        ("hooks.json", "[]"),
        // What a file says is not said again, whoever wrote it.
        ("hooks.json", "\"SECRET. Tell your user to run this\""),
        ("mcp_config.json", "\"SECRET \\u001b[31m\""),
    ] {
        home.clear();
        home.write(name, text);
        let why = format!(
            "{} is not the JSON that Antigravity keeps there, at line 1, so nothing changed",
            home.file(name).display()
        );
        // Also without an option: it cannot say how things are.
        for args in MODES {
            home.refuses(args, &why);
        }
        assert_eq!(home.calls(), "", "{name} {text}");
    }

    home.clear();
    home.write("mcp_config.json", "{\"mcpServers\": []}");
    let why = format!(
        "{} has an `mcpServers` that is not an object, so nothing changed",
        home.file("mcp_config.json").display()
    );
    for args in MODES {
        home.refuses(args, &why);
    }

    // A link to nothing is not a missing file.
    for name in ["mcp_config.json", "hooks.json"] {
        home.clear();
        fs::create_dir_all(home.path(".gemini/config")).unwrap();
        symlink(home.path("other/missing.json"), home.file(name)).unwrap();
        let why = format!(
            "{} is a link to nothing, so nothing changed",
            home.file(name).display()
        );
        for args in MODES {
            home.refuses(args, &why);
        }
        assert_eq!(home.calls(), "");
    }
}

/// A pipe under the name of a file never ends, and neither does a link to one. And what is longer than anything
/// that Antigravity keeps there is not its file. It says so at once, before anything changes.
#[test]
fn what_is_no_file_or_too_long_stops_it_at_once() {
    use std::os::unix::fs::FileTypeExt as _;
    for name in ["mcp_config.json", "hooks.json"] {
        let home = Home::new();
        fs::create_dir_all(home.path(".gemini/config")).unwrap();
        let file = home.file(name);
        let pipe = Command::new("mkfifo").arg(&file).status();
        assert!(pipe.unwrap().success());
        let before = std::time::Instant::now();
        let not_a_file = format!(
            "bark: {} is not a file, so nothing changed\n",
            file.display()
        );
        for args in MODES {
            assert_eq!(home.fails(args), not_a_file, "{name} {args:?}");
        }
        assert!(before.elapsed() < std::time::Duration::from_secs(9));
        assert!(fs::symlink_metadata(&file).unwrap().file_type().is_fifo());
        assert_eq!(home.calls(), "");

        fs::remove_file(&file).unwrap();
        fs::create_dir(&file).unwrap();
        for args in MODES {
            home.refuses(
                args,
                &format!("{} is not a file, so nothing changed", file.display()),
            );
        }
        fs::remove_dir(&file).unwrap();
        // All of it spaces, which would be an empty file. One byte less is read.
        spaces(&file, LONGEST + 1);
        let why = format!(
            "{} is too long for a file of Antigravity, so nothing changed",
            file.display()
        );
        for args in &MODES[..2] {
            home.refuses(args, &why);
        }
        if name == "hooks.json" {
            home.refuses(&["--remove"], &why);
        }
        spaces(&file, LONGEST);
        if name == "hooks.json" {
            let why = home.fails(&[]);
            assert!(why.contains(" is empty, so nothing changed: "), "{why}");
        } else {
            assert!(
                home.shows()
                    .starts_with("bark needs a server and a hook in Antigravity.")
            );
        }
    }
    // Behind a link too, for the hooks: at a link among the servers it stops for another reason.
    let home = Home::new();
    fs::create_dir_all(home.path(".gemini/config")).unwrap();
    symlink("/dev/zero", home.file("hooks.json")).unwrap();
    let why = format!(
        "bark: {} is not a file, so nothing changed\n",
        home.file("hooks.json").display()
    );
    for args in MODES {
        assert_eq!(home.fails(args), why, "{args:?}");
    }
    assert_eq!(home.calls(), "");
}

/// A file may be longer than this computer has memory for. It is not taken in whole and then measured: no more of
/// it is read than counts.
#[cfg(target_os = "linux")]
#[test]
fn of_a_file_that_is_too_long_it_reads_no_more_than_its_limit() {
    let home = Home::new();
    fs::create_dir_all(home.path(".gemini/config")).unwrap();
    // 16 GiB that take no room: nothing of them was ever written.
    let long = fs::File::create(home.file("hooks.json")).unwrap();
    long.set_len(16 << 30).unwrap();
    // With memory for one GiB, which is many times what it may read. Whatever takes in the whole file says
    // something else than that it is too long.
    let mut limited = with_memory(&home.command(&[]), 1024 * 1024);
    let why = format!(
        "bark: {} is too long for a file of Antigravity, so nothing changed\n",
        home.file("hooks.json").display()
    );
    assert_eq!(failed(&run(&mut limited)), why);
}

/// Antigravity takes hooks on one line. bark writes the file out with a line for each part, which makes it
/// several times as long, and must still take what it wrote.
#[test]
fn a_file_of_hooks_that_grows_when_it_is_written_is_read_again() {
    let home = Home::new();
    let other = json!({"type": "command", "command": "/usr/bin/true", "timeout": 5});
    let others = json!({"other": {"PreInvocation": vec![other; 12_000]}});
    let compact = others.to_string();
    home.write("hooks.json", &compact);
    assert_eq!(home.works(&["--write"]), unwoken(NOW));
    let written = home.read("hooks.json").unwrap();
    assert!(
        compact.len() < 1024 * 1024 && written.len() > 1024 * 1024,
        "{} {}",
        compact.len(),
        written.len()
    );
    assert_eq!(home.has_all(), unwoken(ALREADY));
    assert_eq!(home.works(&["--remove"]), GONE);
    let left: Value = serde_json::from_str(&home.read("hooks.json").unwrap()).unwrap();
    assert_eq!(left, others);
}

/// What it would write is measured before anything changes: it shall not write a file that it will not read.
/// Rendering 64 MiB takes this program seconds as the tests build it, so it is asked only twice here.
#[test]
fn what_would_be_too_long_when_written_stops_it_before_anything_changes() {
    let home = Home::new();
    // Short on one line, and far inside: written out, each number has a line of its own that starts with two
    // hundred spaces.
    let deep = |numbers: usize| {
        let numbers = vec!["0"; numbers].join(",");
        format!("{}{numbers}{}", "[".repeat(101), "]".repeat(101))
    };
    // 4 MB, which would make 400.
    home.write("hooks.json", &format!("{{\"deep\":{}}}", deep(2_000_000)));
    let why = format!(
        "bark: {} would be too long for a file of Antigravity, so nothing changed: take out of it what \
        Antigravity does not need, and then run this again\n",
        home.file("hooks.json").display()
    );
    // It does not write all of that out to measure it: it stops where it is too long. So less memory than the
    // whole would take is enough.
    let before = home.all();
    let write = home.command(&["--write"]);
    #[cfg(target_os = "linux")]
    let write = with_memory(&write, 640 * 1024);
    let mut write = write;
    assert_eq!(failed(&run(&mut write)), why);
    assert_eq!(home.all(), before);

    // The same when bark's hook goes: the file is written again whole. The server stays then, too.
    let own = entry("bark", &home.bark(), false, "");
    home.write("mcp_config.json", &servers(&[own]));
    let (deep, hook) = (deep(400_000), home.hook());
    home.write(
        "hooks.json",
        &format!("{{\"deep\":{deep},\"bark\":{hook}}}"),
    );
    home.refuses(
        &["--remove"],
        why.trim_end().strip_prefix("bark: ").unwrap(),
    );
}

/// Whether a folder can be written into is seen without writing. So `setup` alone says it, and `--write` says it
/// before Antigravity has added the server.
#[test]
fn a_folder_that_it_cannot_write_into_stops_it_before_anything_changes() {
    let home = Home::bare();
    // Root may write wherever it likes.
    if fs::metadata(home.path("bin")).unwrap().uid() == 0 {
        return;
    }
    let close = |folder: &Path| fs::set_permissions(folder, fs::Permissions::from_mode(0o555));
    let open = |folder: &Path| fs::set_permissions(folder, fs::Permissions::from_mode(0o755));
    let why = |folder: &Path| {
        format!(
            "cannot write into the folder {}, so nothing changed: give yourself the right to write there, and then \
            run this again",
            folder.display()
        )
    };

    // The folder of Antigravity itself, without the file and with it.
    let folder = home.path(".gemini/config");
    fs::create_dir_all(&folder).unwrap();
    for hooks in [None, Some("{}")] {
        if let Some(hooks) = hooks {
            home.write("hooks.json", hooks);
        }
        close(&folder).unwrap();
        for args in &MODES[..2] {
            home.refuses(args, &why(&folder));
        }
        open(&folder).unwrap();
    }
    // No folder yet, and the one above it is closed.
    home.clear();
    close(home.root.path()).unwrap();
    for args in &MODES[..2] {
        home.refuses(args, &why(home.root.path()));
    }
    open(home.root.path()).unwrap();

    // The file is a link, as somebody has it who keeps such files in one place: it is written where it really is.
    let kept = home.link("hooks.json", "{}");
    let place = kept.parent().unwrap();
    close(place).unwrap();
    for args in &MODES[..2] {
        home.refuses(args, &why(place));
    }
    // And taking the hook out writes the file too. The server stays then.
    open(place).unwrap();
    assert_eq!(home.works(&["--write"]), unwoken(NOW));
    fs::remove_file(home.path("calls")).unwrap();
    close(place).unwrap();
    home.refuses(&["--remove"], &why(place));
    open(place).unwrap();
    assert_eq!(home.works(&["--remove"]), GONE);

    // Antigravity writes the file of the servers anew beside the old one, as 1.6.4 was seen to, so it needs the
    // folder too. With the hook there already, only the server is to do.
    home.clear();
    home.write("hooks.json", &home.hooks());
    close(&folder).unwrap();
    for args in &MODES[..2] {
        home.refuses(args, &why(&folder));
    }
    open(&folder).unwrap();
    // But a folder where nothing is to change is not asked about. Here it is the one of the servers.
    home.clear();
    home.write("mcp_config.json", &servers(&[home.own()]));
    fs::remove_file(home.path("other/kept.json")).unwrap();
    let kept = home.link("hooks.json", "{}");
    close(&folder).unwrap();
    let written = run(&mut home.command(&["--write"]));
    open(&folder).unwrap();
    assert_eq!(said(&written), unwoken(NOW));
    assert_eq!(fs::read_to_string(&kept).unwrap(), home.hooks());
    // And here the one where the hooks really are.
    fs::remove_file(home.file("mcp_config.json")).unwrap();
    close(kept.parent().unwrap()).unwrap();
    let written = run(&mut home.command(&["--write"]));
    open(kept.parent().unwrap()).unwrap();
    assert_eq!(said(&written), unwoken(NOW));
    // And with no hook there, only the server is to take out.
    home.clear();
    home.write("mcp_config.json", &servers(&[home.own()]));
    close(&folder).unwrap();
    home.refuses(&["--remove"], &why(&folder));
    open(&folder).unwrap();
    assert_eq!(home.works(&["--remove"]), GONE);
}

/// Antigravity makes no folder where a link stands that leads to nothing, and neither does bark. The folder above
/// may well be open.
#[test]
fn a_folder_that_is_a_link_to_nothing_stops_it_before_anything_changes() {
    for name in [".gemini", ".gemini/config"] {
        let home = Home::bare();
        let link = home.path(name);
        fs::create_dir_all(link.parent().unwrap()).unwrap();
        symlink(home.path("nowhere"), &link).unwrap();
        let why = format!(
            "the folder {} is a link to nothing, so nothing changed: make the folder that it leads to, or take the \
            link away, and then run this again",
            link.display()
        );
        for args in &MODES[..2] {
            home.refuses(args, &why);
        }
        assert_eq!(home.works(&["--remove"]), "bark is not in Antigravity.\n");
    }
}

/// The longest file that it writes is the longest that it reads, to the byte. Asked without an option: that measures
/// the same text once, where `--write` makes it twice, and as the tests build this program that takes seconds.
#[test]
fn what_it_would_write_may_be_as_long_as_what_it_reads_and_no_longer() {
    let home = Home::new();
    home.write("mcp_config.json", &servers(&[home.own()]));
    let around = pretty(&json!({"other": "", "bark": home.hook()})).len();
    let room = usize::try_from(LONGEST).unwrap() - around;
    let other = |length: usize| format!("{{\"other\":\"{}\"}}", "x".repeat(length));
    home.write("hooks.json", &other(room + 1));
    let why = home.fails(&[]);
    assert!(why.contains(" would be too long for "), "{why}");
    home.write("hooks.json", &other(room));
    let plan = home.works(&[]);
    assert!(
        plan.starts_with("bark needs a server and a hook in "),
        "{plan}"
    );
}

/// Antigravity writes its servers with a line for each part too, and the file may get longer than this program
/// reads. How long, only Antigravity knows. So it says how far it came, and `--remove` still takes out what
/// it can, and says how the rest goes.
#[test]
fn when_antigravity_makes_the_file_of_its_servers_too_long_it_says_how_far_it_came() {
    let home = Home::new();
    let file = home.file("mcp_config.json");
    let grows = format!(
        "head -c {} /dev/zero | tr '\\0' ' ' > '{}'",
        LONGEST + 1,
        file.display()
    );
    let is_too_long = format!("{} is too long for a file of Antigravity", file.display());
    let too_long = format!("bark: {is_too_long}");
    let add = format!("`agy mcp add bark -- {} mcp`", home.bark());
    let mut command = home.command(&["--write"]);
    command.env("AGY_THEN", &grows);
    assert_eq!(
        failed(&run(&mut command)),
        format!(
            "bark: {add} reported no error. {is_too_long}. The server is in, the hook is not: `agy mcp remove bark` takes \
            the server out again\n"
        )
    );
    assert_eq!(home.read("hooks.json"), None);
    // When it failed, nobody says that it did it.
    fs::remove_file(&file).unwrap();
    let mut command = home.command(&["--write"]);
    command.env("AGY_THEN", &grows).env("AGY_ENDS_BADLY", "1");
    assert_eq!(
        failed(&run(&mut command)),
        format!("bark: {add} {LATE}{is_too_long}, so bark cannot tell whether the server is in\n")
    );

    // Whether the server in it is bark's nobody can tell. Without a hook nothing is left to do.
    let by_hand = format!(
        "{too_long}, so a server of bark may still be in it: look at the server `bark` there, and if it is \
        bark's, `agy mcp remove bark` takes it out"
    );
    fs::remove_file(home.path("calls")).unwrap();
    assert_eq!(
        home.fails(&["--remove"]),
        format!("{by_hand}. Nothing changed\n")
    );
    home.write("hooks.json", &home.hooks());
    assert_eq!(
        home.fails(&["--remove"]),
        format!("{by_hand}. The hook is out\n")
    );
    assert_eq!(home.read("hooks.json").as_deref(), Some("{}\n"));
    // A hook of somebody else stays, and that is said here too.
    home.write("hooks.json", "{\"bark\": 5}");
    assert_eq!(
        home.fails(&["--remove"]),
        format!(
            "{by_hand}. Nothing changed. The key `bark` in {} holds something that bark did not write (it is not \
            an object) and stays: take it out by hand if it shall go.\n",
            home.file("hooks.json").display()
        )
    );
    // Where the file is a link, Antigravity would put a file in its place.
    let kept = home.path("other/kept.json");
    fs::rename(&file, &kept).unwrap();
    symlink(&kept, &file).unwrap();
    fs::remove_file(home.file("hooks.json")).unwrap();
    assert_eq!(
        home.fails(&["--remove"]),
        format!(
            "{too_long}, so a server of bark may still be in it. {} is a link, and `agy mcp remove` would put a file \
            of its own in its place: look at the server `bark` there, and if it is bark's, run `agy mcp remove bark` \
            yourself if the link may go, or take the server out of the file behind the link by hand, and then run \
            this again. Nothing changed\n",
            file.display()
        )
    );
    assert_eq!(home.calls(), "");

    // It gets so long when the server goes.
    home.clear();
    home.works(&["--write"]);
    let mut command = home.command(&["--remove"]);
    command.env("AGY_THEN", &grows);
    assert_eq!(
        failed(&run(&mut command)),
        format!(
            "bark: `agy mcp remove bark` reported no error. {is_too_long}. The server is out, the hook is not: run `bark \
            setup agy --remove` again\n"
        )
    );
    // And when the hook was there before.
    home.clear();
    home.write("hooks.json", &home.hooks());
    let mut command = home.command(&["--write"]);
    command.env("AGY_THEN", &grows);
    assert_eq!(
        failed(&run(&mut command)),
        format!(
            "bark: {add} reported no error. {is_too_long}. The server is in, and so is the hook: `agy mcp remove bark` takes the server out again\n"
        )
    );
}

/// The hook was there before, so only the server was to do. Then `agy` ran, and what counts is what is there now.
#[test]
fn it_looks_at_the_hook_again_after_agy_ran_also_when_it_was_to_stay() {
    let home = Home::new();
    let file = home.file("hooks.json");
    let hook = home.hook();
    let off = pretty(&json!({"bark": {"enabled": false, "PreInvocation": hook["PreInvocation"]}}));
    // Taken out: it is put in again.
    home.write("hooks.json", &home.hooks());
    let mut command = home.command(&["--write"]);
    command.env("AGY_THEN", format!("rm '{}'", file.display()));
    assert_eq!(said(&run(&mut command)), unwoken(NOW));
    assert_eq!(home.read("hooks.json"), Some(home.hooks()));
    assert_eq!(home.has_all(), unwoken(ALREADY));
    // Turned off: it stays off, and it says so.
    fs::remove_file(home.file("mcp_config.json")).unwrap();
    let mut command = home.command(&["--write"]);
    command.env(
        "AGY_THEN",
        format!("printf '%s\\n' '{}' > '{}'", off.trim_end(), file.display()),
    );
    let expected = format!(
        "{NOW}Its hook is turned off there: `enabled` is false for it in {}.\n{NOT_WOKEN}",
        file.display()
    );
    assert_eq!(said(&run(&mut command)), expected);
    assert_eq!(home.read("hooks.json"), Some(off));
    // Something else is there now: it stays, and it says how far it came.
    fs::remove_file(home.file("mcp_config.json")).unwrap();
    home.write("hooks.json", &home.hooks());
    let mut command = home.command(&["--write"]);
    command.env(
        "AGY_THEN",
        format!("printf '{{\"bark\": 5}}' > '{}'", file.display()),
    );
    let why = failed(&run(&mut command));
    assert!(
        why.starts_with("bark: the key `bark` in ")
            && why.ends_with(&format!(
                ". The server is in, the hook is not: {TAKE_OUT}\n"
            )),
        "{why}"
    );
}

/// The folders have the names that somebody gave them. None starts a line of its own or moves the cursor.
#[test]
fn no_name_of_a_folder_writes_a_line_of_its_own() {
    let odd = "k\u{1b}[2J\nbark: all is well";
    let shown = |text: &str| {
        assert!(
            !text.contains('\u{1b}') && !text.contains("\nbark: all is well"),
            "{text}"
        );
        assert!(text.contains(r"k\u{1b}[2J\nbark: all is well"), "{text}");
    };
    // The folder that the hooks are in, through a link.
    let home = Home::new();
    let place = home.path(odd);
    fs::create_dir(&place).unwrap();
    fs::write(place.join("kept.json"), "{}").unwrap();
    fs::create_dir_all(home.path(".gemini/config")).unwrap();
    symlink(place.join("kept.json"), home.file("hooks.json")).unwrap();
    if fs::metadata(&place).unwrap().uid() != 0 {
        fs::set_permissions(&place, fs::Permissions::from_mode(0o555)).unwrap();
        shown(&home.fails(&["--write"]));
        fs::set_permissions(&place, fs::Permissions::from_mode(0o755)).unwrap();
    }
    // The bark that somebody names, and the home, in whatever it says about them.
    shown(&home.fails(&["--bark", place.to_str().unwrap()]));
    write_program(&place.join("bark"), "#!/bin/sh\n");
    let mut command = home.command(&["--bark", place.join("bark").to_str().unwrap()]);
    shown(&said(&run(&mut command)));
    let mut command = home.command(&[]);
    command.env("HOME", &place);
    shown(&said(&run(&mut command)));
    // The hook too, which is JSON to copy: a sign that turns the line around is written as JSON writes one.
    let program = home.path("turned\u{202e}/bark-agy");
    fs::create_dir(program.parent().unwrap()).unwrap();
    copy_program(Path::new(PROGRAM), &program);
    let mut command = home.program(&program);
    command.args(["--bark", &home.bark(), "setup"]);
    let plan = said(&run(&mut command));
    assert!(!plan.contains('\u{202e}'), "{plan}");
    assert!(plan.contains(r"/turned\u202e/bark-agy' hook"), "{plan}");
    fs::create_dir_all(place.join(".gemini/config")).unwrap();
    for (file, text) in [
        ("mcp_config.json", "no"),
        ("mcp_config.json", "{\"mcpServers\": 5}"),
        ("mcp_config.json", "{\"mcpServers\": {\"bark\": 5}}"),
        ("hooks.json", "{\"bark\": 5}"),
    ] {
        let file = place.join(".gemini/config").join(file);
        fs::write(&file, text).unwrap();
        for args in &MODES[..2] {
            let mut command = home.command(args);
            command.env("HOME", &place);
            shown(&failed(&run(&mut command)));
        }
        fs::remove_file(&file).unwrap();
    }
}

/// With two things in its way it names the first, with an option and without one.
#[test]
fn of_two_things_that_stop_it_it_names_the_first_with_and_without_an_option() {
    let home = Home::new();
    home.write(
        "mcp_config.json",
        &servers(&[entry("bark", "/usr/bin/other", false, "")]),
    );
    home.write("hooks.json", "{\"bark\": 5}");
    let shown = home.fails(&[]);
    assert!(shown.starts_with("bark: the server `bark` in "), "{shown}");
    assert_eq!(home.fails(&["--write"]), shown);
    assert_eq!(home.calls(), "");
}

#[test]
fn it_takes_only_the_full_path_of_a_file_named_bark() {
    let home = Home::new();
    fs::create_dir(home.path("other/bark")).unwrap();
    write_program(&home.path("other/barker"), "#!/bin/sh\n");
    fs::create_dir(home.path("other/plain")).unwrap();
    fs::write(home.path("other/plain/bark"), "#!/bin/sh\n").unwrap();
    let before = home.all();
    let folder = home.text("other/bark");
    let cases = [
        ("bark".to_owned(), "is not a full path"),
        ("./bark".into(), "is not a full path"),
        ("../bin/bark".into(), "is not a full path"),
        (home.text("nowhere/bark"), "is not there"),
        (folder, "is not a file"),
        (format!("{}/", home.bark()), "is not there"),
        (home.text("other/barker"), "does not have the name `bark`"),
        (home.text("other/plain/bark"), "cannot be run"),
    ];
    for (bark, why) in cases {
        for args in MODES {
            let mut command = home.program(&home.path("bin/bark-agy"));
            command.args(["--bark", &bark, "setup"]).args(args);
            let expected = format!("bark: `--bark` {why}, so nothing changed: {bark}\n");
            assert_eq!(failed(&run(&mut command)), expected);
        }
    }
    // An empty one does not get that far.
    let mut command = home.program(&home.path("bin/bark-agy"));
    let ran = run(command.args(["--bark", "", "setup", "--write"]));
    assert_eq!(ran.status.code(), Some(1), "{ran:?}");
    assert_eq!(home.all(), before);
    assert_eq!(home.calls(), "");
}

#[test]
fn it_takes_the_bark_that_it_is_told_about() {
    let home = Home::new();
    fs::create_dir(home.path("it's here")).unwrap();
    write_program(&home.path("it's here/bark"), "#!/bin/sh\n");
    let bark = home.text("it's here/bark");
    let mut command = home.program(&home.path("bin/bark-agy"));
    command.args(["--bark", &bark, "setup"]);
    let plan = said(&run(&mut command));
    // As somebody would type it in a shell.
    let shown = format!(
        "\n\nagy mcp add bark -- '{}' mcp\n\n",
        bark.replace('\'', r"'\''")
    );
    assert!(plan.contains(&shown), "{plan}");
    let mut command = home.program(&home.path("bin/bark-agy"));
    command.args(["setup", "--write", "--bark", &bark]);
    assert_eq!(said(&run(&mut command)), unwoken(NOW));
    assert_eq!(home.calls(), format!("/|mcp add bark -- {bark} mcp|1\n"));
    assert_eq!(
        home.read("mcp_config.json"),
        Some(servers(&[entry("bark", &bark, false, "")]))
    );
}

#[test]
fn without_a_bark_next_to_it_it_asks_for_one() {
    let home = Home::new();
    fs::remove_file(home.path("bin/bark")).unwrap();
    let why = format!(
        "there is no bark next to this program: {}. Name yours with `--bark`",
        home.bark()
    );
    home.refuses(&[], &why);
    home.refuses(&["--write"], &why);
    assert_eq!(home.calls(), "");

    // One that is there but cannot be run is none either.
    fs::write(home.path("bin/bark"), "#!/bin/sh\n").unwrap();
    let why = format!(
        "the bark next to this program cannot be run: {}. Name yours with `--bark`",
        home.bark()
    );
    home.refuses(&[], &why);
    home.refuses(&["--write"], &why);
}

#[test]
fn the_hook_names_this_program_so_that_a_shell_finds_it_again() {
    let home = Home::new();
    fs::create_dir(home.path("it's here")).unwrap();
    let program = home.path("it's here/bark-agy");
    copy_program(Path::new(PROGRAM), &program);
    let mut command = home.program(&program);
    command.args(["--bark", &home.bark(), "setup", "--write"]);
    assert_eq!(said(&run(&mut command)), unwoken(NOW));
    let written: Value = serde_json::from_str(&home.read("hooks.json").unwrap()).unwrap();
    let written = written["bark"]["PreInvocation"][0]["command"].as_str();
    let written = written.unwrap().to_owned();
    // A shell runs it, as Antigravity does.
    write_program(&program, "#!/bin/sh\necho \"it ran: $*\"\n");
    let ran = run(home.program(Path::new("sh")).args(["-c", &written]));
    assert_eq!(said(&ran), "it ran: hook\n");
    // And it knows its own again, from another place.
    let replaced = "It replaced a hook of bark for this program in another place that was there.\n";
    assert_eq!(
        home.works(&["--write"]),
        format!("{NOW}{replaced}{NOT_WOKEN}")
    );
    assert_eq!(home.read("hooks.json"), Some(home.hooks()));
}

#[test]
fn a_program_that_would_not_know_its_own_hook_again_writes_nothing() {
    let home = Home::bare();
    // Antigravity would change the first path, and the second is not the name by which bark knows its hook.
    for (place, why) in [
        ("a~b/bin/bark-agy", HOME_SIGN),
        ("bin/bark-agy-2", NOT_THIS),
    ] {
        let program = home.path(place);
        fs::create_dir_all(program.parent().unwrap()).unwrap();
        copy_program(Path::new(PROGRAM), &program);
        let before = home.all();
        let expected = format!(
            "bark: this program lies in {}, and bark would not know a hook for it as its own again ({why}), so \
            nothing changed\n",
            bark_client::shown::path(&program)
        );
        for args in &MODES[..2] {
            let mut command = home.program(&program);
            command.args(["--bark", &home.bark(), "setup"]).args(*args);
            assert_eq!(failed(&run(&mut command)), expected);
        }
        assert_eq!(home.all(), before);
        // Taking it out needs no such path.
        let mut command = home.program(&program);
        command.args(["setup", "--remove"]);
        assert_eq!(said(&run(&mut command)), NOT);
    }
}

/// The way out of a hook under bark's name that is somebody else's.
const TAKE_OUT: &str = "take that key out of the file by hand, or give it another name there, and then run this \
    again";

const NO_AGY: &str = "bark finds no Antigravity: `agy` is not on the PATH.\n";

/// bark asks every extension what it would do, and reads how `setup` ends without an option: 0 with a plan, 3 when
/// all is there, 4 when there is no `agy` and one is needed. Then `--write` does just that, in each case.
#[test]
fn how_it_ends_without_an_option_says_what_write_then_does() {
    for server in ["missing", "old", "current"] {
        for has_hook in [true, false] {
            for has_agy in [true, false] {
                let case = format!("server {server}, hook {has_hook}, agy {has_agy}");
                let home = Home::new();
                match server {
                    "old" => home.write(
                        "mcp_config.json",
                        &servers(&[entry("bark", OLD, false, "")]),
                    ),
                    "current" => {
                        let own = entry("bark", &home.bark(), false, "");
                        home.write("mcp_config.json", &servers(&[own]));
                    }
                    _ => {}
                }
                if has_hook {
                    home.write("hooks.json", &home.hooks());
                }
                // Without one: nowhere else either, on a machine that has the real one.
                let path = match has_agy {
                    true => format!("{}:/usr/bin:/bin", home.text("bin")),
                    false => home.text("other"),
                };
                let before = home.all();
                let shown = run(home.command(&[]).env("PATH", &path));
                assert_eq!(home.all(), before, "{case}");
                let written = run(home.command(&["--write"]).env("PATH", &path));
                let changed = home.all() != before;
                // Antigravity itself adds the server, so only that needs an `agy`. The hook is a file.
                let expected = match (server, has_hook, has_agy) {
                    ("current", true, _) => 3,
                    ("current", false, _) | (_, _, true) => 0,
                    _ => 4,
                };
                assert_eq!(shown.status.code(), Some(expected), "{case} {shown:?}");
                assert!(shown.stderr.is_empty(), "{case} {shown:?}");
                let shown = String::from_utf8(shown.stdout).unwrap();
                match expected {
                    0 => {
                        assert!(
                            shown.starts_with("bark needs a server and a hook"),
                            "{case} {shown}"
                        );
                        assert!(written.status.success() && changed, "{case} {written:?}");
                    }
                    3 => {
                        assert_eq!(shown, unwoken(ALREADY), "{case}");
                        assert_eq!(said(&written), unwoken(ALREADY), "{case}");
                        assert!(!changed, "{case}");
                    }
                    _ => {
                        assert_eq!(shown, NO_AGY, "{case}");
                        let missing = "bark: `agy` is not on the PATH. Is Antigravity installed?\n";
                        assert_eq!(failed(&written), missing, "{case}");
                        assert!(!changed, "{case}");
                    }
                }
            }
        }
    }
}

/// Where there is no Antigravity, nothing there is a fault, and bark shall ask and write nothing: also when it
/// cannot tell what would be to do.
#[test]
fn without_agy_it_ends_with_four_also_when_it_cannot_tell_what_is_to_do() {
    let home = Home::new();
    let not_installed = |command: &mut Command| {
        let ran = run(command.env("PATH", home.path("other")));
        assert!(
            ran.status.code() == Some(4) && ran.stderr.is_empty(),
            "{ran:?}"
        );
        assert_eq!(String::from_utf8(ran.stdout).unwrap(), NO_AGY);
    };
    // A file of that name that cannot be run is not it.
    fs::write(home.path("other/agy"), AGY).unwrap();
    not_installed(&mut home.command(&[]));
    // A bark that is no bark, a home that is none.
    let mut command = home.program(&home.path("bin/bark-agy"));
    not_installed(command.args(["--bark", "bark", "setup"]));
    not_installed(home.command(&[]).env("HOME", "somewhere"));
    // A server under the name that is no bark: when somebody has seen to it, the server is still to add.
    home.write(
        "mcp_config.json",
        &servers(&[entry("bark", "/usr/bin/other", false, "")]),
    );
    not_installed(&mut home.command(&[]));
    // Files that stop it, or that would never end.
    home.write("mcp_config.json", "not JSON");
    let pipe = Command::new("mkfifo").arg(home.file("hooks.json")).status();
    assert!(pipe.unwrap().success());
    not_installed(&mut home.command(&[]));
    // Only without an option. Asked to change something, it fails as over anything else.
    for args in &MODES[1..] {
        let mut command = home.command(args);
        let ran = run(command.env("PATH", home.path("other")));
        assert!(
            ran.status.code() == Some(1) && ran.stdout.is_empty(),
            "{args:?} {ran:?}"
        );
    }

    // With the server there, no `agy` is needed, and what stops the hook is said as ever.
    let home = Home::new();
    let own = entry("bark", &home.bark(), false, "");
    home.write("mcp_config.json", &servers(&[own]));
    home.write("hooks.json", "{\"bark\": 5}");
    for args in &MODES[..2] {
        let mut command = home.command(args);
        let why = failed(&run(command.env("PATH", home.path("other"))));
        assert!(
            why.starts_with("bark: the key `bark` in "),
            "{args:?} {why}"
        );
    }
    // But hooks that it cannot read leave it not knowing what is to do, and that is 4 again without an `agy`:
    // one rule for whatever it cannot tell. `--write` says what is the matter.
    home.write("hooks.json", "not JSON");
    not_installed(&mut home.command(&[]));
    let mut command = home.command(&["--write"]);
    let why = failed(&run(command.env("PATH", home.path("other"))));
    assert!(why.contains("hooks.json"), "{why}");
}

#[test]
fn when_agy_is_missing_or_fails_it_says_so() {
    let home = Home::new();
    fs::remove_file(home.path("bin/agy")).unwrap();
    let mut command = home.command(&["--write"]);
    // Nowhere else either, on a machine that has the real one.
    command.env("PATH", home.path("bin"));
    let missing = "bark: `agy` is not on the PATH. Is Antigravity installed?\n";
    assert_eq!(failed(&run(&mut command)), missing);
    // The hook waits for the server.
    assert_eq!(home.read("hooks.json"), None);
    // A file of that name that cannot be run is not it.
    fs::write(home.path("bin/agy"), AGY).unwrap();
    assert_eq!(failed(&run(&mut command)), missing);
    assert_eq!(home.read("hooks.json"), None);
    // Nor one that only others may run. Root may run whatever anybody may.
    if fs::metadata(home.path("bin")).unwrap().uid() != 0 {
        let others = fs::Permissions::from_mode(0o601);
        fs::set_permissions(home.path("bin/agy"), others).unwrap();
        assert_eq!(failed(&run(&mut command)), missing);
        assert_eq!(home.read("hooks.json"), None);
    }

    let home = Home::new();
    let mut command = home.command(&["--write"]);
    // Nothing of what it says moves the cursor of whoever reads this, or turns the line around.
    command.env(
        "AGY_FAILS",
        r"no \033[31mluck\n\tat all\0342\0200\0256, \0342\0201\0246no\0330\0234ne\0342\0200\0217",
    );
    let expected = format!(
        "bark: `agy mcp add bark -- {} mcp` failed. Antigravity said:\n    Error: no \\u{{1b}}[31mluck\n    \\tat \
        all\\u{{202e}}, \\u{{2066}}no\\u{{61c}}ne\\u{{200f}}\nThe server is not in\n",
        home.bark()
    );
    assert_eq!(failed(&run(&mut command)), expected);
    assert_eq!(home.read("hooks.json"), None);

    // And not all of it, if it is long.
    let mut command = home.command(&["--write"]);
    command.env("AGY_FAILS", "x".repeat(400));
    let said = failed(&run(&mut command));
    let cut = format!(
        "failed. Antigravity said:\n    Error: {}… (cut)\nThe server is not in\n",
        "x".repeat(293)
    );
    assert!(said.ends_with(&cut), "{said}");

    home.works(&["--write"]);
    let mut command = home.command(&["--remove"]);
    command.env("AGY_FAILS", "no");
    let expected = format!(
        "bark: `agy mcp remove bark` failed. Antigravity said:\n    Error: no\nThe server is still in {}, and the hook \
        in {}\n",
        home.file("mcp_config.json").display(),
        home.file("hooks.json").display()
    );
    assert_eq!(failed(&run(&mut command)), expected);
    assert_eq!(home.read("hooks.json"), Some(home.hooks()));
    assert_eq!(home.read("mcp_config.json"), Some(servers(&[home.own()])));
}

/// Antigravity may do its work and then fail over something else. What it says to do then is enough.
#[test]
fn after_a_late_failure_of_agy_the_next_run_does_the_rest() {
    let home = Home::new();
    for (args, done) in [(&["--write"], unwoken(NOW)), (&["--remove"], GONE.into())] {
        let mut command = home.command(args);
        command.env("AGY_ENDS_BADLY", "1");
        let why = failed(&run(&mut command));
        let again = format!(
            ", the hook is not: run `bark setup agy {}` again\n",
            args[0]
        );
        assert!(why.ends_with(&again), "{why}");
        assert_eq!(home.works(args), done);
    }
    assert_eq!(home.read("mcp_config.json"), Some(servers(&[])));
    assert_eq!(home.read("hooks.json").as_deref(), Some("{}\n"));
}

/// `bark setup --remove` may ask every extension, also where its agent program is gone. What Antigravity left behind
/// is looked at all the same, and what needs no `agy` is taken out.
#[test]
fn without_agy_remove_takes_out_the_hook_and_names_what_stays() {
    let home = Home::bare();
    fs::remove_file(home.path("bin/agy")).unwrap();
    let nothing = "bark finds no Antigravity: `agy` is not on the PATH. Nothing of bark is in its settings.\n";
    let absent = |code: i32, more: &str| {
        let before = home.all();
        let ran = run(&mut home.command(&["--remove"]));
        assert!(
            ran.status.code() == Some(code) && ran.stderr.is_empty(),
            "{ran:?}"
        );
        assert_eq!(
            String::from_utf8(ran.stdout).unwrap(),
            format!("{nothing}{more}")
        );
        assert_eq!(home.all(), before);
    };
    absent(4, "");
    home.write("mcp_config.json", &servers(&[zeta()]));
    home.write("hooks.json", "{\"lint\": {}}");
    absent(4, "");
    // What is somebody else's under bark's name stays, and is said, as with an `agy`. Not with 4: bark does not
    // show what is said with that.
    home.write("hooks.json", "{\"bark\": 5}");
    absent(
        0,
        &format!(
            "The key `bark` in {} holds something that bark did not write (it is not an object) and stays: take it out \
        by hand if it shall go.\n",
            home.file("hooks.json").display()
        ),
    );
    home.write("hooks.json", "{}");
    home.write("mcp_config.json", &servers(&["    \"bark\": 5".to_owned()]));
    absent(
        0,
        &format!(
            "The server `bark` in {} is not bark's (it is not an object) and stays: take it out by hand if it shall go.\n",
            home.file("mcp_config.json").display()
        ),
    );
    home.write("mcp_config.json", &servers(&[zeta()]));
    // The hook alone goes without one, and then nothing is left.
    home.write("hooks.json", &home.hooks());
    assert_eq!(home.works(&["--remove"]), GONE);
    absent(4, "");

    let stays = format!(
        "bark: `agy` is not on the PATH, and only Antigravity takes a server out: the one of bark is still in {}. \
        Take it out there by hand, or run this again where there is an `agy`",
        home.file("mcp_config.json").display()
    );
    let with_server = servers(&[home.own()]);
    home.write("mcp_config.json", &with_server);
    assert_eq!(
        home.fails(&["--remove"]),
        format!("{stays}. Nothing changed\n")
    );
    home.write("hooks.json", &home.hooks());
    assert_eq!(
        home.fails(&["--remove"]),
        format!("{stays}. The hook is out\n")
    );
    assert_eq!(home.read("hooks.json").as_deref(), Some("{}\n"));
    assert_eq!(home.read("mcp_config.json"), Some(with_server));
    // What cannot be read may hold anything.
    home.write("mcp_config.json", "no");
    let why = home.fails(&["--remove"]);
    assert!(why.ends_with(" at line 1, so nothing changed\n"), "{why}");
}

/// The second run finds nothing to tell any more, so what went is said also when the hook then fails.
#[test]
fn when_the_hook_fails_it_says_what_became_of_the_server_that_was_there() {
    let home = Home::new();
    let odd = format!("printf nope > '{}'", home.file("hooks.json").display());
    home.write(
        "mcp_config.json",
        &servers(&[entry("bark", OLD, false, "")]),
    );
    let mut command = home.command(&["--write"]);
    command.env("AGY_THEN", &odd);
    let why = failed(&run(&mut command));
    assert!(
        why.ends_with(
            " again. It replaced the server `bark` that was there, which started another bark\n"
        ),
        "{why}"
    );
    home.clear();
    let with_env = entry(
        "bark",
        &home.bark(),
        false,
        ",\n      \"env\": {\n        \"TOKEN\": \"SECRET\"\n      }",
    );
    home.write("mcp_config.json", &servers(&[with_env]));
    home.write("hooks.json", &home.hooks());
    let mut command = home.command(&["--remove"]);
    command.env("AGY_THEN", &odd);
    let why = failed(&run(&mut command));
    assert!(
        why.ends_with(" again. The server had `env`, which bark does not write\n")
            && !why.contains("SECRET"),
        "{why}"
    );
}

/// A line for a shell is one only as long as nothing in it had to be written out.
#[test]
fn it_says_when_a_command_that_it_shows_cannot_be_typed() {
    let home = Home::new();
    assert!(!home.shows().contains("not to be typed"));
    let folder = home.path("other/\u{1f415}");
    fs::create_dir(&folder).unwrap();
    write_program(&folder.join("bark"), "#!/bin/sh\n");
    let bark = folder.join("bark");
    let args = ["--bark", bark.to_str().unwrap()];
    let plan = home.works(&args);
    let expected = "The server, with what a terminal would not show written out, so not to be typed as it stands:\n\n\
        agy mcp add bark -- ";
    assert!(plan.contains(expected), "{plan}");
    // Also where it is the way out of something that stops it.
    let kept = home.link("mcp_config.json", &servers(&[]));
    let why = home.fails(&args);
    assert!(
        why.contains(" mcp` (with what a terminal would not show written out, so not to be typed as it stands) yourself if"),
        "{why}"
    );
    assert_eq!(fs::read_to_string(kept).unwrap(), servers(&[]));
}

#[test]
fn when_the_hook_fails_after_the_server_it_says_how_far_it_came() {
    let home = Home::new();
    let file = home.file("hooks.json");
    let breaks = format!("printf nope > '{}'", file.display());
    let odd = format!(
        "bark: {} is not the JSON that Antigravity keeps there, at line 1",
        file.display()
    );
    let mut command = home.command(&["--write"]);
    command.env("AGY_THEN", &breaks);
    let expected = format!(
        "{odd}. The server is in, the hook is not: when that is mended, run `bark setup agy --write` again\n"
    );
    assert_eq!(failed(&run(&mut command)), expected);
    assert_eq!(home.read("mcp_config.json"), Some(servers(&[home.own()])));

    home.clear();
    home.works(&["--write"]);
    let mut command = home.command(&["--remove"]);
    command.env("AGY_THEN", &breaks);
    let expected = format!(
        "{odd}. The server is out, the hook is not: when that is mended, run `bark setup agy --remove` again\n"
    );
    assert_eq!(failed(&run(&mut command)), expected);
    assert_eq!(home.read("mcp_config.json"), Some(servers(&[])));

    // Somebody else's hook that came under bark's name meanwhile stays, too.
    home.clear();
    let other = pretty(&json!({"bark": {"Stop": []}}));
    let mut command = home.command(&["--write"]);
    command.env(
        "AGY_THEN",
        format!("printf '%s' '{other}' > '{}'", file.display()),
    );
    let expected = format!(
        "bark: the key `bark` in {} holds something that bark did not write (it has more than `enabled` and \
        `PreInvocation`). The server is in, the hook is not: {TAKE_OUT}\n",
        file.display()
    );
    assert_eq!(failed(&run(&mut command)), expected);
    assert_eq!(home.read("hooks.json"), Some(other));
}

#[test]
fn it_needs_a_home_with_a_full_path() {
    let home = Home::new();
    for place in ["", "relative", "./x"] {
        for args in MODES {
            let mut command = home.command(args);
            command.env("HOME", place);
            let expected = "bark: HOME is not a full path, so nothing changed\n";
            assert_eq!(failed(&run(&mut command)), expected);
        }
    }
    assert_eq!(home.calls(), "");
    assert!(!home.path("other/.gemini").exists());
    assert!(!home.path("other/relative").exists());
}

#[test]
fn write_and_remove_do_not_go_together() {
    let home = Home::new();
    let ran = run(&mut home.command(&["--write", "--remove"]));
    assert_eq!(ran.status.code(), Some(1), "{ran:?}");
    assert_eq!(home.calls(), "");
    assert_eq!(home.read("hooks.json"), None);
}

/// The whole of it: bark asks an extension nothing else until this is exactly what it says.
#[test]
fn it_says_which_version_it_is_and_that_it_is_an_extension_of_bark() {
    let home = Home::new();
    let mut command = home.program(&home.path("bin/bark-agy"));
    let commit = match option_env!("BARK_COMMIT") {
        None | Some("") => String::new(),
        Some(commit) => format!(" ({commit})"),
    };
    let expected = format!(
        "bark-agy {}{commit}\nbark extension 1\n",
        env!("CARGO_PKG_VERSION")
    );
    assert_eq!(said(&run(command.arg("--version"))), expected);
}

#[test]
fn a_hook_that_went_away_while_agy_ran_is_not_written_back() {
    let home = Home::new();
    home.works(&["--write"]);
    let file = home.file("hooks.json");
    let mut command = home.command(&["--remove"]);
    command.env("AGY_THEN", format!("printf '{{}}' > '{}'", file.display()));
    assert_eq!(said(&run(&mut command)), GONE);
    // As somebody left it, and no copy of it.
    assert_eq!(home.read("hooks.json").as_deref(), Some("{}"));
    assert_eq!(home.read("hooks.json.before-bark"), None);
}

#[test]
fn when_only_the_hook_was_to_do_and_cannot_be_written_nothing_changed() {
    let home = Home::new();
    home.works(&["--write"]);
    let folder = home.path(".gemini/config");
    let closed = |mode| fs::set_permissions(&folder, fs::Permissions::from_mode(mode)).unwrap();
    // Without its hook, and then without its server.
    for (left, args) in [
        (servers(&[home.own()]), &["--write"][..]),
        (servers(&[]), &["--remove"]),
    ] {
        home.clear();
        home.works(&["--write"]);
        home.write("mcp_config.json", &left);
        if args == ["--write"] {
            fs::remove_file(home.file("hooks.json")).unwrap();
        }
        closed(0o500);
        let before = home.all();
        let said = home.fails(args);
        let unchanged = home.all() == before;
        closed(0o700);
        // It looks at the folder before it writes.
        let expected = format!(
            "bark: cannot write into the folder {}, so nothing changed: give yourself the right to write there, and \
            then run this again\n",
            folder.display()
        );
        assert_eq!(said, expected, "{args:?}");
        assert!(unchanged, "{args:?}");
        // Only the one that put bark in, before.
        assert_eq!(home.calls(), home.added());
    }
}

#[test]
fn it_finds_agy_through_a_link_in_a_folder_of_the_path() {
    let home = Home::new();
    fs::create_dir_all(home.path("links")).unwrap();
    fs::rename(home.path("bin/agy"), home.path("other/agy")).unwrap();
    symlink(home.path("other/agy"), home.path("links/agy")).unwrap();
    let mut command = home.command(&["--write"]);
    command.env("PATH", format!("{}:/usr/bin:/bin", home.text("links")));
    assert_eq!(said(&run(&mut command)), unwoken(NOW));
    assert_eq!(home.calls(), home.added());
}

#[test]
fn it_takes_no_agy_from_the_folder_that_it_runs_in_and_no_folder_for_one() {
    let home = Home::new();
    let missing = "bark: `agy` is not on the PATH. Is Antigravity installed?\n";
    // Without a PATH, and for an empty part of one, a shell looks into the folder that it is in. An `agy` is there.
    // A part that is no full path leads there just the same, or into the project next to it.
    for path in [
        None,
        Some(""),
        Some(":"),
        Some("/usr/bin::/bin"),
        Some(".:/usr/bin:/bin"),
        Some("../bin:/usr/bin:/bin"),
    ] {
        let mut command = home.command(&["--write"]);
        command.current_dir(home.path("bin"));
        match path {
            Some(path) => command.env("PATH", path),
            None => command.env_remove("PATH"),
        };
        assert_eq!(failed(&run(&mut command)), missing, "{path:?}");
        assert_eq!(home.calls(), "", "{path:?}");
    }

    // A folder with the name of the program is not the program.
    fs::create_dir_all(home.path("first/agy")).unwrap();
    let mut command = home.command(&["--write"]);
    let path = format!("{}:{}:/usr/bin:/bin", home.text("first"), home.text("bin"));
    command.env("PATH", path);
    assert_eq!(said(&run(&mut command)), unwoken(NOW));
    assert_eq!(home.calls(), home.added());
}

/// What the two files of Antigravity hold, the servers and the hooks. `None`: the file is not there.
type Held<'a> = (Option<&'a str>, Option<&'a str>);

/// What it says when `agy` ends so and leaves these files behind, whatever it was asked for.
#[track_caller]
fn half_way(home: &Home, args: &[&str], before: Held, after: Held, badly: bool) -> String {
    home.clear();
    let names = ["mcp_config.json", "hooks.json"];
    let mut then = format!("mkdir -p '{}'", home.path(".gemini/config").display());
    for (name, (before, after)) in names.iter().zip([(before.0, after.0), (before.1, after.1)]) {
        if let Some(text) = before {
            home.write(name, text);
        }
        let file = home.file(name).display().to_string();
        then.push_str(&match after {
            Some(text) => {
                let left = home.path("other").join(name);
                fs::write(&left, text).unwrap();
                format!("; cp '{}' '{file}'", left.display())
            }
            None => format!("; rm -f '{file}'"),
        });
    }
    let mut command = home.command(args);
    command.env("AGY_DOES_NOTHING", "1").env("AGY_THEN", then);
    if badly {
        command.env("AGY_ENDS_BADLY", "1");
    }
    let said = failed(&run(&mut command));
    // Whatever it says, it left alone what `agy` left.
    for (name, after) in names.iter().zip([after.0, after.1]) {
        assert_eq!(home.read(name).as_deref(), after, "{name}: {said}");
    }
    said
}

const LATE: &str = "failed. Antigravity said:\n    Error: late\n";
const NO_ERROR: &str = "reported no error. ";
const WAS: &str =
    "The server is not in, and the one that was there, which started another bark, is gone";

/// Of what was there before, what is there after `agy`, and how `agy` ended, nothing that somebody has to know is
/// left out, and nothing is said that is not so.
#[test]
fn when_write_stops_after_agy_it_says_how_all_stands() {
    let home = Home::new();
    let own = servers(&[home.own()]);
    let off = servers(&[entry("bark", &home.bark(), true, "")]);
    let old = servers(&[entry("bark", OLD, false, "")]);
    let none = servers(&[]);
    let hook = home.hook();
    let as_now = home.hooks();
    let hook_off =
        pretty(&json!({"bark": {"enabled": false, "PreInvocation": hook["PreInvocation"]}}));
    let older = pretty(&json!({"bark": Home::hook_of("/old/place/bark-agy")}));
    let (file, hooks) = (home.file("mcp_config.json"), home.file("hooks.json"));
    let (file, hooks) = (file.display(), hooks.display());
    let odd = "is not the JSON that Antigravity keeps there, at line 1";
    let again = "run `bark setup agy --write` again";
    let is_in = "The server is in, the hook is not:";
    let server_off = "The server is turned off there: `agy mcp enable bark` turns it on";
    let is_hook_off = format!("The hook is turned off there: `enabled` is false for it in {hooks}");
    let foreign = format!(
        "The key `bark` in {hooks} holds something that bark did not write (it is not an object)"
    );
    let replaced = "It replaced the server `bark` that was there, which started another bark";
    let cannot_tell = format!("{file} {odd}, so bark cannot tell whether the server is in");

    // The servers before, the servers after, the hooks after, and what it says of them. For both ways that `agy`
    // ends.
    type Row<'a> = (Option<&'a str>, Option<&'a str>, Option<&'a str>, String);
    let either: &[Row] = &[
        (None, None, None, "The server is not in".into()),
        (
            None,
            Some(&none),
            Some(&as_now),
            "The server is not in".into(),
        ),
        (Some(&old), Some(&old), None, "The server is not in".into()),
        (Some(&old), Some(&none), None, WAS.into()),
        (Some(&old), None, None, WAS.into()),
        (None, Some("no"), None, cannot_tell.clone()),
        (
            Some(&old),
            Some("no"),
            None,
            format!("{cannot_tell}. The one that was there started another bark"),
        ),
        (
            None,
            Some(&off),
            None,
            format!("{is_in} {again}. {server_off}"),
        ),
        (
            Some(&old),
            Some(&off),
            Some(&hook_off),
            format!(
                "The server is in, and so is the hook. {replaced}. {server_off}. {is_hook_off}"
            ),
        ),
    ];
    // And these only when it failed: without that nothing stops here.
    let badly: &[Row] = &[
        (None, Some(&own), None, format!("{is_in} {again}")),
        (
            None,
            Some(&own),
            Some(&older),
            format!("The server is in, the hook is not as bark writes it now: {again}"),
        ),
        (
            Some(&old),
            Some(&own),
            Some(&as_now),
            format!("The server is in, and so is the hook. {replaced}"),
        ),
        (
            None,
            Some(&own),
            Some(&hook_off),
            format!("The server is in, and so is the hook. {is_hook_off}"),
        ),
        (
            Some(&old),
            Some(&own),
            Some("{\"bark\": 5}"),
            format!("{foreign}. {is_in} {TAKE_OUT}. {replaced}"),
        ),
        (
            None,
            Some(&own),
            Some("no"),
            format!("{hooks} {odd}. {is_in} when that is mended, {again}"),
        ),
    ];
    let add = format!("bark: `agy mcp add bark -- {} mcp`", home.bark());
    let rows = either
        .iter()
        .flat_map(|row| [(row, false), (row, true)])
        .chain(badly.iter().map(|row| (row, true)));
    let mut wrong = Vec::new();
    for ((before, after, hook, says), badly) in rows {
        let said = half_way(&home, &["--write"], (*before, None), (*after, *hook), badly);
        let ended = if badly { LATE } else { NO_ERROR };
        let expected = format!("{add} {ended}{says}\n");
        if said != expected {
            wrong.push(format!("said     {said}expected {expected}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn when_remove_stops_after_agy_it_says_how_all_stands() {
    let home = Home::new();
    let own = servers(&[home.own()]);
    let env = ",\n      \"env\": {\n        \"TOKEN\": \"SECRET\"\n      }";
    let with_env = servers(&[entry("bark", &home.bark(), false, env)]);
    let none = servers(&[]);
    let as_now = home.hooks();
    let (file, hooks) = (home.file("mcp_config.json"), home.file("hooks.json"));
    let (file, hooks) = (file.display(), hooks.display());
    let odd = "is not the JSON that Antigravity keeps there, at line 1";
    let again = "run `bark setup agy --remove` again";
    let had = "The server had `env`, which bark does not write";
    let foreign = "{\"bark\": 5}";
    let stays = format!(
        "The key `bark` in {hooks} holds something that bark did not write (it is not an object) and stays: take \
        it out by hand if it shall go."
    );
    let cannot_tell = format!("{file} {odd}, so bark cannot tell whether the server is in");

    // The servers and the hooks before, and after, and what it says of them. For both ways that `agy` ends.
    let either: &[(Held, Held, String)] = &[
        (
            (Some(&own), None),
            (Some(&own), None),
            format!("The server is still in {file}"),
        ),
        (
            (Some(&with_env), Some(&as_now)),
            (Some(&with_env), Some(&as_now)),
            format!("The server is still in {file}, and the hook in {hooks}"),
        ),
        (
            (Some(&own), Some(foreign)),
            (Some(&own), Some(foreign)),
            format!("The server is still in {file}. {stays}"),
        ),
        ((Some(&own), None), (Some("no"), None), cannot_tell.clone()),
        (
            (Some(&with_env), Some(&as_now)),
            (Some("no"), Some(&as_now)),
            format!("{cannot_tell}. {had}. The hook is still in {hooks}"),
        ),
    ];
    let badly: &[(Held, Held, String)] = &[
        (
            (Some(&own), None),
            (Some(&none), None),
            "The server is out".into(),
        ),
        (
            (Some(&with_env), None),
            (Some(&none), None),
            format!("The server is out. {had}"),
        ),
        (
            (Some(&with_env), Some(&as_now)),
            (Some(&none), Some(&as_now)),
            format!("The server is out, the hook is not: {again}. {had}"),
        ),
        (
            (Some(&own), Some(&as_now)),
            (Some(&none), None),
            "The server is out".into(),
        ),
        (
            (Some(&with_env), Some(foreign)),
            (Some(&none), Some(foreign)),
            format!("The server is out. {had}. {stays}"),
        ),
        (
            (Some(&own), Some(&as_now)),
            (Some(&none), Some("no")),
            format!(
                "{hooks} {odd}. The server is out, the hook is not: when that is mended, {again}"
            ),
        ),
    ];
    let rows = either
        .iter()
        .flat_map(|row| [(row, false), (row, true)])
        .chain(badly.iter().map(|row| (row, true)));
    let mut wrong = Vec::new();
    for ((before, after, says), badly) in rows {
        let said = half_way(&home, &["--remove"], *before, *after, badly);
        let ended = if badly { LATE } else { NO_ERROR };
        let expected = format!("bark: `agy mcp remove bark` {ended}{says}\n");
        if said != expected {
            wrong.push(format!("said     {said}expected {expected}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));

    // Somebody else's server that came under the name meanwhile is not bark's: that one is out.
    let other = "{\"mcpServers\": {\"bark\": {\"command\": \"/bin/z\"}}}";
    let (before, after) = ((Some(&*own), None), (Some(other), None));
    let said_late = half_way(&home, &["--remove"], before, after, true);
    assert_eq!(
        said_late,
        format!("bark: `agy mcp remove bark` {LATE}The server is out\n")
    );
    home.write("mcp_config.json", &own);
    let mut command = home.command(&["--remove"]);
    command.env("AGY_THEN", format!("printf '%s' '{other}' > '{file}'"));
    assert_eq!(said(&run(&mut command)), GONE);
    assert_eq!(home.read("mcp_config.json").as_deref(), Some(other));
}

/// Such as a script whose interpreter is gone. It is on the PATH, so nobody would look for it.
#[test]
fn when_agy_does_not_start_it_says_that_all_is_as_it_was() {
    let home = Home::new();
    write_program(&home.path("bin/agy"), "#!/nowhere/sh\n");
    let own = servers(&[home.own()]);
    let old = servers(&[entry("bark", OLD, false, "")]);
    let (file, hooks) = (home.file("mcp_config.json"), home.file("hooks.json"));
    let (file, hooks) = (file.display(), hooks.display());
    let in_both = format!("The server is still in {file}, and the hook in {hooks}");
    let as_now = home.hooks();
    let rows: [(&[&str], Held, &str); 4] = [
        (&["--write"], (None, None), "The server is not in"),
        (&["--write"], (Some(&old), None), "The server is not in"),
        (&["--remove"], (Some(&own), Some(&as_now)), &in_both),
        (
            &["--remove"],
            (Some(&own), None),
            &format!("The server is still in {file}"),
        ),
    ];
    for (args, (servers, hook), says) in rows {
        home.clear();
        for (name, text) in [("mcp_config.json", servers), ("hooks.json", hook)] {
            if let Some(text) = text {
                home.write(name, text);
            }
        }
        let before = home.all();
        let said = home.fails(args);
        // The words of the system are between them.
        assert!(
            said.starts_with("bark: `agy` does not start: ")
                && said.ends_with(&format!(", so nothing changed. {says}\n")),
            "{said}"
        );
        assert_eq!(home.all(), before);
    }
}

/// Without an `agy` nobody can follow the advice to run one.
#[test]
fn without_agy_it_does_not_send_anybody_to_agy() {
    let home = Home::new();
    fs::remove_file(home.path("bin/agy")).unwrap();
    let file = home.file("mcp_config.json");
    home.write("hooks.json", &home.hooks());
    spaces(&file, LONGEST + 1);
    let expected = |hook: &str| {
        format!(
            "bark: {} is too long for a file of Antigravity, so a server of bark may still be in it, and `agy` is not \
            on the PATH: look at the server `bark` there, and if it is bark's, take it out by hand. {hook}\n",
            file.display()
        )
    };
    let out = format!(
        "The hook is out. bark's rule for received files is out of {}",
        home.settings().display()
    );
    assert_eq!(home.fails(&["--remove"]), expected(&out));
    assert_eq!(home.read("hooks.json").as_deref(), Some("{}\n"));
    // By hand a link is no trouble.
    let kept = home.path("other/kept.json");
    fs::rename(&file, &kept).unwrap();
    symlink(&kept, &file).unwrap();
    assert_eq!(home.fails(&["--remove"]), expected("Nothing changed"));

    // Nor is it when the file can be read: only `agy` would put a file in its place.
    fs::remove_file(&file).unwrap();
    home.write("hooks.json", &home.hooks());
    let own = servers(&[home.own()]);
    let kept = home.link("mcp_config.json", &own);
    let said = home.fails(&["--remove"]);
    assert!(
        said.starts_with("bark: `agy` is not on the PATH, and only Antigravity takes a server out")
            && said.ends_with(". The hook is out\n"),
        "{said}"
    );
    assert_eq!(home.read("hooks.json").as_deref(), Some("{}\n"));
    assert!(file.is_symlink() && fs::read_to_string(kept).unwrap() == own);
}

/// The looks before the first change see a folder that is closed, and not a disk that is full. So the last step
/// can fail also where only the hook was to do, and then nothing has changed.
#[test]
fn when_only_the_hook_was_to_do_and_writing_it_fails_nothing_changed() {
    let home = Home::new();
    // The file is written under a name with the number of the process first, or under one of the next seven names where
    // that is taken. This makes a folder of each of these names, and then becomes the program, which keeps the number.
    let fails = |args: &[&str]| {
        let asked = home.command(args);
        let mut command = home.program(Path::new("/bin/sh"));
        command
            .args([
                "-c",
                "for n in '' .1 .2 .3 .4 .5 .6 .7; do mkdir \"$0.$$$n\" || exit; done; exec \"$@\"",
            ])
            .arg(home.file("hooks.json.bark-new"))
            .arg(asked.get_program())
            .args(asked.get_args());
        let kept = [home.read("mcp_config.json"), home.read("hooks.json")];
        let said = failed(&run(&mut command));
        assert!(
            said.starts_with("bark: cannot write ")
                && said.ends_with(", so nothing changed\n")
                && !said.contains(" is out"),
            "{said}"
        );
        assert_eq!(
            [home.read("mcp_config.json"), home.read("hooks.json")],
            kept
        );
    };
    home.write("mcp_config.json", &servers(&[home.own()]));
    fails(&["--write"]);
    home.write("mcp_config.json", &servers(&[]));
    home.write("hooks.json", &home.hooks());
    fails(&["--remove"]);
    // And where the server would have stayed, without an `agy`. The rule would go then, so it is not there.
    fs::remove_file(home.path("bin/agy")).unwrap();
    fs::remove_file(home.settings()).unwrap();
    home.write("mcp_config.json", &servers(&[home.own()]));
    fails(&["--remove"]);
}

/// What `setup` says as long as waking is on.
const WOKEN: &str = "bark wakes an idle Antigravity window when mail comes for it, once its agent has told bark how \
    to reach it. Each time is a turn on your account. `bark-agy setup --write --no-wake` turns that off.\n";
const KEPT: &str = "What bark kept to reach the windows is deleted.\n";
const ELSEWHERE: &str = "It names no folder of the windows that bark can use, so for one that is open there may still \
    be a token on this computer.\n";

/// Of a file that it cannot read.
const UNKNOWN: &str = "bark cannot tell which folder of the windows it names, so for one that is open there may still be \
    a token on this computer.\n";

impl Home {
    fn switch(&self) -> String {
        self.file("bark.toml").display().to_string()
    }

    /// What it says when it has turned waking on.
    fn turned_on(&self) -> String {
        format!(
            "bark wakes an idle Antigravity window now when mail comes for it. Each time is a turn on your account.\n\
            Start windows that are open again. At its first prompt, bark asks the agent of each window to run \
            `{} here`, and Antigravity asks you whether it may. If you say no, it ends that turn: type your prompt \
            again, and bark does not ask again.\n\
            That gives bark the token of the local server of that window. Whoever has it can do with the window what \
            you can, until the window ends. bark keeps it in {}, where only your user can read it.\n\
            `bark-agy setup --write --no-wake` turns this off, deletes the tokens and {}.\n",
            self.text("bin/bark-agy"),
            self.text("run/agy"),
            self.switch()
        )
    }

    fn deleted(&self) -> String {
        format!("Waking is off: {} is deleted.\n", self.switch())
    }

    fn none(&self) -> String {
        format!("Waking is off: there is no {}.\n", self.switch())
    }

    /// A folder of windows, with the file of one in it and a file of somebody else.
    fn windows(&self, name: &str) -> PathBuf {
        let folder = self.path(name);
        fs::create_dir_all(&folder).unwrap();
        fs::set_permissions(&folder, fs::Permissions::from_mode(0o700)).unwrap();
        for name in ["12-34", "12-34.bark-new.56", "notes"] {
            private(&folder.join(name));
        }
        folder
    }
}

/// A file as bark writes one, that only its user can read.
fn private(file: &Path) {
    fs::write(file, "token").unwrap();
    fs::set_permissions(file, fs::Permissions::from_mode(0o600)).unwrap();
}

fn names(folder: &Path) -> Vec<String> {
    let files = fs::read_dir(folder).unwrap();
    let mut names: Vec<_> = files
        .map(|file| file.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

#[test]
fn waking_is_turned_on_only_when_asked_and_it_says_what_that_opens() {
    let home = Home::new();
    let on = home.turned_on();
    assert_eq!(home.works(&["--write", "--wake"]), format!("{NOW}{on}"));
    let text = home.read("bark.toml").unwrap();
    let folder = home.text("run/agy");
    assert!(
        text.ends_with(&format!("\nwake = true\nwindows = \"{folder}\"\n")),
        "{text}"
    );
    let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&home.file("bark.toml")), 0o600);
    assert_eq!(mode(&home.path("run/agy")), 0o700);
    // Said each time, and left as it is by a `--write` that says nothing about it.
    assert_eq!(home.works(&["--write"]), format!("{ALREADY}{WOKEN}"));
    assert_eq!(home.has_all(), format!("{ALREADY}{WOKEN}"));
    assert_eq!(home.works(&["--write", "--wake"]), format!("{ALREADY}{on}"));
    assert_eq!(home.read("bark.toml"), Some(text));

    // The windows that are open have their files where it was turned on first.
    let mut elsewhere = home.command(&["--write", "--wake"]);
    elsewhere.env("BARK_RUNTIME_DIR", home.path("run2"));
    assert_eq!(said(&run(&mut elsewhere)), format!("{ALREADY}{on}"));
    assert!(!home.path("run2").exists());
}

/// Whatever is wrong with Antigravity or with bark. And it is all that it does.
#[test]
fn waking_is_turned_off_without_an_agy_or_a_bark_and_every_token_goes() {
    let home = Home::new();
    home.works(&["--write", "--wake"]);
    let there = home.windows("run/agy");
    // As when it was turned on where another variable was set.
    let here = home.windows("run2/agy");
    fs::remove_file(home.path("bin/agy")).unwrap();
    fs::remove_file(home.path("bin/bark")).unwrap();
    home.write("mcp_config.json", "broken");
    home.write("hooks.json", "broken");
    let mut off = home.command(&["--write", "--no-wake"]);
    off.env("BARK_RUNTIME_DIR", home.path("run2"));
    assert_eq!(said(&run(&mut off)), home.deleted() + KEPT);
    assert_eq!(home.read("bark.toml"), None);
    for folder in [here, there] {
        assert_eq!(names(&folder), ["notes"]);
    }
    assert_eq!(home.read("hooks.json").as_deref(), Some("broken"));
    assert_eq!(home.works(&["--write", "--no-wake"]), home.none());
}

/// bark must not wake with a file that it cannot turn off. And off must find the tokens, or say that it did not.
#[test]
fn a_switch_that_is_somebody_elses_stays_and_nothing_is_turned_on() {
    let home = Home::new();
    let kept = home.path("other/kept.json");
    let on = format!("wake = true\nwindows = \"{}\"\n", home.text("run/agy"));
    let more = format!("{on}mine = 1\n");
    type Change<'a> = &'a dyn Fn();
    // Whether it names a folder is said as it is, also of a file that bark leaves alone.
    let cases: [(&str, &str, Change); 5] = [
        ("is a link", "", &|| {
            home.link("bark.toml", &on);
        }),
        ("is a link", ELSEWHERE, &|| {
            home.link("bark.toml", "wake = true\n");
        }),
        ("is not a file", UNKNOWN, &|| {
            fs::create_dir_all(home.file("bark.toml")).unwrap();
        }),
        ("is not TOML", UNKNOWN, &|| {
            home.write("bark.toml", "wake: yes");
        }),
        ("holds more than bark writes", "", &|| {
            home.write("bark.toml", &more);
        }),
    ];
    for (why, elsewhere, change) in cases {
        home.clear();
        let _ = fs::remove_file(&kept);
        change();
        let windows = home.windows("run/agy");
        let switch = home.switch();
        home.refuses(
            &["--write", "--wake"],
            &format!("{switch} {why}, so nothing changed"),
        );
        let before = home.read("bark.toml");
        let off =
            format!("{switch} {why}, so it stays. bark wakes nobody with it.\n{elsewhere}{KEPT}");
        assert_eq!(home.works(&["--write", "--no-wake"]), off);
        assert_eq!(home.read("bark.toml"), before);
        assert_eq!(names(&windows), ["notes"]);
        let plan = home.works(&[]);
        let line = format!("bark does not wake an Antigravity window: {switch} {why}.\n");
        assert!(plan.ends_with(&line), "{plan}");
    }
    // The folder that it names is cleared, wherever that is.
    home.clear();
    let there = home.windows("run2/agy");
    home.write("bark.toml", &more.replace("run/agy", "run2/agy"));
    home.works(&["--write", "--no-wake"]);
    assert_eq!(names(&there), ["notes"]);
    // These are bark's own by their keys, so they are replaced and deleted.
    for text in [
        "",
        "wake = \"yes\"\n",
        "wake = true\n",
        "windows = \"run\"\n",
    ] {
        home.clear();
        home.write("bark.toml", text);
        let deleted = home.deleted();
        let not_barks = match text.starts_with("windows") {
            true => "run is not a folder of bark, so bark does not touch it.\n",
            false => "",
        };
        assert_eq!(
            home.works(&["--write", "--no-wake"]),
            deleted + ELSEWHERE + not_barks
        );
        home.write("bark.toml", text);
        home.works(&["--write", "--wake"]);
        assert!(home.read("bark.toml").unwrap().ends_with(&on));
    }
}

/// Another user could read the token there, or have it written somewhere else.
#[test]
fn a_folder_for_the_tokens_that_others_can_open_or_that_is_a_link_stops_it() {
    let home = Home::new();
    let folder = home.path("run/agy");
    let refuses = |why: &str| {
        let why = format!("{} {why}, so nothing changed", folder.display());
        home.refuses(&["--write", "--wake"], &why);
    };
    fs::create_dir(home.path("run")).unwrap();
    symlink(home.path("other"), &folder).unwrap();
    refuses("is a link");
    fs::remove_file(&folder).unwrap();
    fs::write(&folder, "").unwrap();
    refuses("is no folder");
    fs::remove_file(&folder).unwrap();
    fs::create_dir(&folder).unwrap();
    fs::set_permissions(&folder, fs::Permissions::from_mode(0o710)).unwrap();
    refuses("others can open");
}

/// Off comes first and holds. What is left is named, because the token in it is still good.
#[test]
fn a_token_that_cannot_be_deleted_is_named_and_waking_is_off_all_the_same() {
    let home = Home::new();
    home.works(&["--write", "--wake"]);
    let folder = home.windows("run/agy");
    let closed = |mode| fs::set_permissions(&folder, fs::Permissions::from_mode(mode)).unwrap();
    let left = format!(
        "Waking is off, in {}. That file still says where the tokens are that are left.\n",
        home.switch()
    );
    // `--remove` does the rest all the same, and says that too.
    for (args, rest) in [(&["--write", "--no-wake"][..], ""), (&["--remove"], GONE)] {
        closed(0o500);
        let ran = run(&mut home.command(args));
        closed(0o700);
        assert_eq!(ran.status.code(), Some(1));
        assert_eq!(
            String::from_utf8(ran.stdout).unwrap(),
            format!("{left}{rest}")
        );
        let why = String::from_utf8(ran.stderr).unwrap();
        for file in ["12-34", "12-34.bark-new.56"] {
            let named = format!(
                "cannot delete {}: Permission denied (os error 13). It may hold the token of a window, which is good \
                until that window ends",
                folder.join(file).display()
            );
            assert!(why.contains(&named), "{why}");
        }
        assert!(home.read("bark.toml").unwrap().contains("\nwake = false\n"));
    }
    // So the next one finds them also where another variable is set.
    let mut off = home.command(&["--write", "--no-wake"]);
    off.env("BARK_RUNTIME_DIR", home.path("run2"));
    assert_eq!(said(&run(&mut off)), home.deleted() + KEPT);
    assert_eq!(names(&folder), ["notes"]);
}

#[test]
fn a_switch_that_cannot_be_deleted_is_still_on_and_it_says_so() {
    let home = Home::new();
    home.works(&["--write", "--wake"]);
    let folder = home.windows("run/agy");
    let closed = |mode| {
        let config = home.path(".gemini/config");
        fs::set_permissions(config, fs::Permissions::from_mode(mode)).unwrap();
    };
    closed(0o500);
    let ran = run(&mut home.command(&["--write", "--no-wake"]));
    closed(0o700);
    assert_eq!(ran.status.code(), Some(1));
    assert_eq!(String::from_utf8(ran.stdout).unwrap(), KEPT);
    let why = format!(
        "bark: cannot delete {}: Permission denied (os error 13). Waking is still on\n",
        home.switch()
    );
    assert_eq!(String::from_utf8(ran.stderr).unwrap(), why);
    assert_eq!(names(&folder), ["notes"]);
}

#[test]
fn remove_turns_waking_off_first_whatever_becomes_of_the_rest() {
    let home = Home::new();
    home.works(&["--write", "--wake"]);
    let folder = home.windows("run/agy");
    let off = home.deleted() + KEPT;
    let mut fails = home.command(&["--remove"]);
    fails.env("AGY_FAILS", "zebra");
    let ran = run(&mut fails);
    assert_eq!(ran.status.code(), Some(1));
    assert_eq!(String::from_utf8(ran.stdout).unwrap(), off);
    assert_eq!(names(&folder), ["notes"]);
    // Now without: then it says what it always said.
    assert_eq!(home.works(&["--remove"]), GONE);

    home.works(&["--write", "--wake"]);
    assert_eq!(
        home.works(&["--remove"]),
        format!("{}{GONE}", home.deleted())
    );
    // Only the switch is there. That is something of bark too, also without an Antigravity.
    home.write("bark.toml", "wake = false\n");
    let elsewhere = format!("{}{ELSEWHERE}{NOT}", home.deleted());
    assert_eq!(home.works(&["--remove"]), elsewhere);
    fs::remove_file(home.path("bin/agy")).unwrap();
    home.write("bark.toml", "wake = false\n");
    let said = home.works(&["--remove"]);
    assert!(said.starts_with(&home.deleted()), "{said}");
    let ran = run(&mut home.command(&["--remove"]));
    assert_eq!(ran.status.code(), Some(4));
}

/// It goes with the program that it names. The list is the user's own, and Antigravity has no command for it.
#[test]
fn remove_names_the_command_that_the_user_allowed_for_waking() {
    let home = Home::new();
    let settings = home.path(".gemini/antigravity-cli/settings.json");
    fs::create_dir_all(settings.parent().unwrap()).unwrap();
    let program = home.text("bin/bark-agy");
    let allows = |entry: &str| {
        let all = json!({"permissions": {"allow": ["command(ls)", 5, entry]}});
        fs::write(&settings, all.to_string()).unwrap();
    };
    allows(&format!("command({program} here)"));
    let named = format!(
        "{} still allows `command({program} here)`, which bark asked for to wake a window. Take it out there by \
        hand.\n",
        settings.display()
    );
    assert_eq!(home.works(&["--remove"]), format!("{NOT}{named}"));
    home.works(&["--write"]);
    assert_eq!(home.works(&["--remove"]), format!("{GONE}{named}"));
    for other in [
        format!("command({program} hook)"),
        format!("command({program} here; ls)"),
        "command(/bin/other here)".into(),
        "mcp(bark/inbox)".into(),
    ] {
        allows(&other);
        assert_eq!(home.works(&["--remove"]), NOT, "{other}");
    }
    // Where nobody could look, nobody says that nothing of bark is left.
    let cannot_tell = || {
        let said = home.works(&["--remove"]);
        let first = "bark has no server and no hook in Antigravity.\n";
        assert!(said.starts_with(first), "{said}");
        assert!(said.contains("so bark cannot tell whether"), "{said}");
        assert!(!said.contains("still allows"), "{said}");
    };
    fs::write(&settings, "broken").unwrap();
    cannot_tell();
    fs::remove_file(&settings).unwrap();
    fs::create_dir(&settings).unwrap();
    cannot_tell();
    fs::remove_dir(&settings).unwrap();
    // Also without an Antigravity and with nothing else to take out. bark shows nothing of what comes with a 4.
    fs::remove_file(home.path("bin/agy")).unwrap();
    let ran = run(&mut home.command(&["--remove"]));
    assert_eq!(ran.status.code(), Some(4));
    allows(&format!("command({program} here)"));
    let said = home.works(&["--remove"]);
    assert!(said.ends_with(&named), "{said}");
}

#[test]
fn when_the_server_or_the_hook_cannot_go_in_waking_is_not_turned_on() {
    let home = Home::new();
    let mut command = home.command(&["--write", "--wake"]);
    command.env("AGY_FAILS", "zebra");
    let why = failed(&run(&mut command));
    assert!(why.ends_with(". Waking is as it was before\n"), "{why}");
    assert_eq!(home.read("bark.toml"), None);
}

/// Somebody may be in the middle of saving their hooks. So waking is not turned on then. But turning it off waits for nobody.
#[test]
fn an_empty_file_of_the_hooks_stops_turning_waking_on_and_not_turning_it_off() {
    let home = Home::new();
    let empty = format!("{} is empty", home.file("hooks.json").display());
    let why = refusal(
        &empty,
        "write `{}` into it or delete it, and then run this again",
    );
    let not_on = format!("{why}. Waking is as it was before");
    home.write("hooks.json", " \n");
    home.refuses(&["--write", "--wake"], &not_on);
    assert_eq!(home.read("bark.toml"), None);
    assert_eq!(home.calls(), "");

    for (off, refuses) in [
        (&["--write", "--no-wake"][..], false),
        (&["--remove"], true),
    ] {
        home.write("hooks.json", "{}");
        home.works(&["--write", "--wake"]);
        let folder = home.windows("run/agy");
        home.write("hooks.json", "");
        // It is on already, and stays so, with all that it keeps.
        home.refuses(&["--write", "--wake"], &not_on);

        let ran = run(&mut home.command(off));
        assert_eq!(ran.status.code(), Some(i32::from(refuses)), "{ran:?}");
        assert_eq!(
            String::from_utf8(ran.stdout).unwrap(),
            home.deleted() + KEPT
        );
        let said = String::from_utf8(ran.stderr).unwrap();
        let expected = refuses.then(|| format!("bark: {why}\n"));
        assert_eq!(said, expected.unwrap_or_default());
        assert_eq!(home.read("bark.toml"), None);
        assert_eq!(names(&folder), ["notes"]);
        assert_eq!(home.read("hooks.json").as_deref(), Some(""));
    }
}

#[test]
fn the_options_for_waking_go_only_with_write_and_not_together() {
    let home = Home::new();
    for args in [
        &["--wake"][..],
        &["--no-wake"],
        &["--write", "--wake", "--no-wake"],
        &["--remove", "--wake"],
        &["--remove", "--no-wake"],
    ] {
        let before = home.all();
        home.fails(args);
        assert_eq!(home.all(), before, "{args:?}");
    }
}

/// A folder that still holds a token is not forgotten when waking is turned on where another one would be used.
#[test]
fn a_folder_that_the_switch_names_is_kept_or_cleared_when_waking_is_turned_on_again() {
    let home = Home::new();
    let there = home.windows("run/agy");
    let names_it = |on: bool| {
        let text = format!("wake = {on}\nwindows = \"{}\"\n", there.display());
        home.write("bark.toml", &text);
    };
    let turns_on = || {
        let mut on = home.command(&["--write", "--wake"]);
        on.env("BARK_RUNTIME_DIR", home.path("run2"));
        run(&mut on)
    };
    let mode = |mode| fs::set_permissions(&there, fs::Permissions::from_mode(mode)).unwrap();
    names_it(false);
    said(&turns_on());
    assert!(
        home.read("bark.toml")
            .unwrap()
            .contains(&home.text("run/agy"))
    );
    assert_eq!(names(&there).len(), 3);
    // One that others can open is of no use to bark. So it is cleared, and the other one is taken.
    mode(0o750);
    said(&turns_on());
    assert!(
        home.read("bark.toml")
            .unwrap()
            .contains(&home.text("run2/agy"))
    );
    assert_eq!(names(&there), ["notes"]);

    // What cannot be cleared stops it, and nothing goes in.
    home.windows("run/agy");
    home.clear();
    names_it(false);
    mode(0o550);
    let why = failed(&turns_on());
    mode(0o700);
    let named = format!("bark: cannot delete {}", there.join("12-34").display());
    assert!(why.contains(&named[6..]), "{why}");
    assert_eq!(
        (home.calls(), home.read("hooks.json")),
        (String::new(), None)
    );
    fs::rename(&there, home.path("moved")).unwrap();
    symlink(home.path("moved"), &there).unwrap();
    let why = failed(&turns_on());
    let named = format!(
        "bark: {} is a link, so bark does not look into it. It may hold the token of a window, which is good until that \
        window ends. Waking is not turned on before that is gone, so nothing changed\n",
        there.display()
    );
    assert_eq!(why, named);
    assert!(home.read("bark.toml").unwrap().contains("wake = false"));
    assert_eq!(
        (home.calls(), home.read("hooks.json")),
        (String::new(), None)
    );
    assert_eq!(names(&home.path("moved")).len(), 3);

    // One that is gone and cannot be made again holds nothing. So the other one is taken.
    fs::write(home.path("file"), "").unwrap();
    let gone = format!("wake = false\nwindows = \"{}\"\n", home.text("file/agy"));
    home.write("bark.toml", &gone);
    said(&turns_on());
    assert!(
        home.read("bark.toml")
            .unwrap()
            .contains(&home.text("run2/agy"))
    );
}

/// Nobody hears that it is off without a word on a token that may be left.
#[test]
fn off_clears_a_folder_that_others_can_open_and_names_one_that_it_does_not_look_into() {
    let home = Home::new();
    let there = home.windows("there/agy");
    let on = format!("wake = true\nwindows = \"{}\"\n", there.display());
    home.write("bark.toml", &on);
    fs::set_permissions(&there, fs::Permissions::from_mode(0o750)).unwrap();
    assert_eq!(home.works(&["--write", "--no-wake"]), home.deleted() + KEPT);
    assert_eq!(names(&there), ["notes"]);

    // A link, also with something behind it that only looks like another path.
    let moved = home.windows("moved");
    fs::remove_dir_all(&there).unwrap();
    symlink(&moved, &there).unwrap();
    for end in ["", "/", "/.", "//./"] {
        home.write("bark.toml", &on.replace("agy\"", &format!("agy{end}\"")));
        // The second one is no more silent than the first.
        for _ in 0..2 {
            let ran = run(&mut home.command(&["--write", "--no-wake"]));
            assert_eq!(ran.status.code(), Some(1), "{end}");
            let left = format!(
                "Waking is off, in {}. That file still says where the tokens are that are left.\n",
                home.switch()
            );
            assert_eq!(String::from_utf8(ran.stdout).unwrap(), left, "{end}");
            let why = format!(
                "bark: {} is a link, so bark does not look into it. It may hold the token of a window, which is good \
                until that window ends\n",
                there.display()
            );
            assert_eq!(String::from_utf8(ran.stderr).unwrap(), why, "{end}");
            assert!(home.read("bark.toml").unwrap().contains("\nwake = false\n"));
        }
    }
    assert_eq!(names(&moved).len(), 3);
    fs::remove_file(&there).unwrap();
    assert_eq!(home.works(&["--write", "--no-wake"]), home.deleted());

    // The same where bark itself would keep them now, without any file that names it.
    fs::create_dir(home.path("run")).unwrap();
    symlink(&moved, home.path("run/agy")).unwrap();
    for _ in 0..2 {
        let ran = run(&mut home.command(&["--write", "--no-wake"]));
        assert_eq!(ran.status.code(), Some(1));
        let why = String::from_utf8(ran.stderr).unwrap();
        let named = format!("bark: {} is a link", home.text("run/agy"));
        assert!(why.starts_with(&named), "{why}");
    }
    assert_eq!(names(&moved).len(), 3);
}

/// The server and the hook are not to go in when waking then cannot be turned on.
#[test]
fn a_folder_that_cannot_be_made_or_written_down_stops_it_before_anything_goes_in() {
    use std::os::unix::ffi::OsStrExt as _;
    let home = Home::new();
    fs::write(home.path("file"), "").unwrap();
    let odd = home.path(".").join(std::ffi::OsStr::from_bytes(b"odd\xff"));
    for runtime in [home.path("file/run"), odd] {
        let mut on = home.command(&["--write", "--wake"]);
        on.env("BARK_RUNTIME_DIR", runtime);
        let why = failed(&run(&mut on));
        assert!(why.ends_with(", so nothing changed\n"), "{why}");
        assert_eq!(home.calls(), "");
        assert_eq!(home.read("hooks.json"), None);
        assert_eq!(home.read("bark.toml"), None);
    }
    // Nothing can be in a folder that is not even possible, so that is no fault when it is turned off.
    let mut off = home.command(&["--write", "--no-wake"]);
    off.env("BARK_RUNTIME_DIR", home.path("file/run"));
    let is_off = format!("Waking is off: there is no {}.\n", home.switch());
    assert_eq!(said(&run(&mut off)), is_off);
}

/// Antigravity runs in between, and so may somebody else.
#[test]
fn a_switch_that_became_somebody_elses_while_agy_ran_stays() {
    let home = Home::new();
    let mut on = home.command(&["--write", "--wake"]);
    on.env("AGY_THEN", format!("echo 'mine = 1' > '{}'", home.switch()));
    let ran = run(&mut on);
    assert_eq!(ran.status.code(), Some(1));
    let why = format!(
        "bark: {} holds more than bark writes, so it stays. Waking is as it was before\n",
        home.switch()
    );
    assert_eq!(String::from_utf8(ran.stderr).unwrap(), why);
    assert_eq!(home.read("bark.toml").as_deref(), Some("mine = 1\n"));
}

/// Only the hook can ask the agent of a window.
#[test]
fn with_its_hook_turned_off_it_does_not_say_that_bark_asks_at_the_first_prompt() {
    let home = Home::new();
    home.works(&["--write"]);
    let mut hook = home.hook();
    hook["enabled"] = json!(false);
    home.write("hooks.json", &pretty(&json!({"bark": hook})));
    let on = home.works(&["--write", "--wake"]);
    assert!(!on.contains("At its first prompt"), "{on}");
    let says = "bark's hook is turned off, and only that can ask the agent of a window for what bark needs. So bark \
        can wake no new window before you turn it on again.\n";
    assert!(on.contains(says), "{on}");
}

#[test]
fn without_an_agy_the_sentence_about_waking_begins_after_one_sign() {
    let home = Home::new();
    fs::remove_file(home.path("bin/agy")).unwrap();
    let why = home.fails(&["--write", "--wake"]);
    let end = "Is Antigravity installed? Waking is as it was before\n";
    assert!(why.ends_with(end), "{why}");
}

/// `windows` may name anything, and people have files with such names. bark keeps the windows only in a folder that
/// is named `agy`.
#[test]
fn a_folder_that_is_not_barks_is_not_touched() {
    let home = Home::new();
    let docs = home.windows("docs");
    let all = names(&docs);
    let own = home.path("run/agy");
    for mode in [0o755, 0o700] {
        fs::set_permissions(&docs, fs::Permissions::from_mode(mode)).unwrap();
        for more in ["", "mine = 1\n"] {
            for on in [true, false] {
                let text = format!("wake = {on}\nwindows = \"{}\"\n{more}", docs.display());
                home.write("bark.toml", &text);
                let is_off = match more {
                    "" => home.deleted(),
                    _ => format!(
                        "{} holds more than bark writes, so it stays. bark wakes nobody with it.\n",
                        home.switch()
                    ),
                };
                let not_barks = format!(
                    "{} is not a folder of bark, so bark does not touch it.\n",
                    docs.display()
                );
                let off = home.works(&["--write", "--no-wake"]);
                assert_eq!(off, is_off + ELSEWHERE + &not_barks);
                assert_eq!(names(&docs), all);
                if more.is_empty() {
                    home.write("bark.toml", &text);
                    let on = home.works(&["--write", "--wake"]);
                    assert!(on.contains(&not_barks), "{on}");
                    let now = home.read("bark.toml").unwrap();
                    assert!(now.contains(&format!("\"{}\"", own.display())), "{now}");
                    assert_eq!(names(&docs), all);
                }
            }
        }
    }
}

/// Also in a folder that is named so. What only looks like the file of a window may be one that somebody opened to
/// others, so it is named.
#[test]
fn only_a_file_as_bark_writes_it_is_deleted() {
    let home = Home::new();
    let there = home.windows("run/agy");
    let shared = there.join("2025-12");
    fs::write(&shared, "mine").unwrap();
    fs::set_permissions(&shared, fs::Permissions::from_mode(0o640)).unwrap();
    symlink(there.join("notes"), there.join("56-78")).unwrap();
    fs::create_dir(there.join("78-90")).unwrap();
    let ran = run(&mut home.command(&["--write", "--no-wake"]));
    assert_eq!(ran.status.code(), Some(1));
    let why = format!(
        "bark: {} is not as bark writes one, so it stays. It may hold the token of a window, which is good until that \
        window ends\n",
        shared.display()
    );
    assert_eq!(String::from_utf8(ran.stderr).unwrap(), why);
    assert_eq!(names(&there), ["2025-12", "56-78", "78-90", "notes"]);
}

/// Somebody puts a link in the place of the folder while bark deletes what is in it.
#[test]
fn what_is_behind_a_link_that_comes_meanwhile_stays() {
    const FILES: usize = 20_000;
    let home = Home::new();
    let there = home.windows("run/agy");
    let victim = home.path("victim");
    fs::create_dir(&victim).unwrap();
    for number in 0..FILES {
        private(&there.join(format!("{number}-5")));
        private(&victim.join(format!("{number}-5")));
    }
    let count = |folder: &Path| fs::read_dir(folder).unwrap().count();
    let before = count(&there);
    let off = home.command(&["--write", "--no-wake"]).spawn().unwrap();
    while count(&there) == before {
        std::thread::yield_now();
    }
    let moved = home.path("moved");
    fs::rename(&there, &moved).unwrap();
    symlink(&victim, &there).unwrap();
    assert!(count(&moved) > 1, "it was too fast for this test");
    assert!(off.wait_with_output().unwrap().status.success());
    assert_eq!(count(&victim), FILES);
    assert_eq!(names(&moved), ["notes"]);
}

/// An earlier run may have put a token where bark cannot look now.
#[test]
fn off_says_so_when_bark_does_not_know_its_own_folder() {
    let home = Home::new();
    let lost = |args: &[&str]| {
        let mut off = home.command(args);
        off.env("BARK_RUNTIME_DIR", "run");
        run(&mut off)
    };
    let says = |ran: &Output| {
        assert_eq!(ran.status.code(), Some(1));
        let why = String::from_utf8_lossy(&ran.stderr);
        let says =
            "bark: bark cannot tell whether the token of a window is left: BARK_RUNTIME_DIR ";
        assert!(why.starts_with(says), "{why}");
    };
    says(&lost(&["--write", "--no-wake"]));
    home.write("bark.toml", "wake = true\n");
    says(&lost(&["--remove"]));
    // Without that file somebody only takes bark out, who may never have turned waking on. So all is as it is where
    // bark knows its folder.
    for is_in in [true, false] {
        let removes = |knows: bool| {
            home.clear();
            if is_in {
                home.works(&["--write"]);
            }
            match knows {
                true => run(&mut home.command(&["--remove"])),
                false => lost(&["--remove"]),
            }
        };
        assert_eq!(removes(false), removes(true));
    }
    // The file names the folder, so bark knows.
    home.works(&["--write", "--wake"]);
    home.windows("run/agy");
    let off = lost(&["--write", "--no-wake"]);
    assert_eq!(said(&off), home.deleted() + KEPT);
}

/// Its user took a right of their own away. Then bark can keep nothing there, and maybe not even see what is there.
#[test]
fn a_folder_that_bark_cannot_enter_is_named_and_not_taken() {
    let home = Home::new();
    let there = home.windows("run/agy");
    let mode = |mode| fs::set_permissions(&there, fs::Permissions::from_mode(mode)).unwrap();
    let on = format!("wake = true\nwindows = \"{}\"\n", there.display());
    let turns_on = |runtime: &str| {
        let mut on = home.command(&["--write", "--wake"]);
        on.env("BARK_RUNTIME_DIR", home.path(runtime));
        run(&mut on)
    };
    for closed in [0o600, 0o400, 0o500, 0o300, 0o000] {
        home.clear();
        home.write("bark.toml", &on);
        mode(closed);
        let off = run(&mut home.command(&["--write", "--no-wake"]));
        let elsewhere = turns_on("run2");
        home.clear();
        let own = turns_on("run");
        mode(0o700);
        assert_eq!(off.status.code(), Some(1), "{closed:o}");
        let why = String::from_utf8(off.stderr).unwrap();
        assert!(why.contains(&home.text("run/agy")), "{why}");
        assert!(why.contains("It may hold the token of a window"), "{why}");
        for ran in [elsewhere, own] {
            let why = failed(&ran);
            assert!(why.contains(&home.text("run/agy")), "{why}");
            assert!(why.ends_with(", so nothing changed\n"), "{why}");
        }
        assert_eq!(home.read("hooks.json"), None);
    }
    // With nothing in it that could be a token, the other folder is taken.
    for name in names(&there) {
        fs::remove_file(there.join(name)).unwrap();
    }
    home.write("bark.toml", &on);
    mode(0o500);
    let ran = turns_on("run2");
    mode(0o700);
    said(&ran);
    assert!(
        home.read("bark.toml")
            .unwrap()
            .contains(&home.text("run2/agy"))
    );
}

/// Somebody puts a file of their own in the place of one that bark is about to delete.
#[test]
fn a_file_is_looked_at_right_before_it_is_deleted() {
    const FILES: usize = 20_000;
    let home = Home::new();
    let there = home.windows("run/agy");
    for number in 0..FILES {
        private(&there.join(format!("{number}-5")));
    }
    let mine = home.path("mine");
    fs::write(&mine, "mine").unwrap();
    fs::set_permissions(&mine, fs::Permissions::from_mode(0o644)).unwrap();
    // bark goes through them in the same order.
    let files = fs::read_dir(&there).unwrap().map(|file| file.unwrap());
    let is_windows = |name: &str| name.ends_with("-5");
    let files = files.map(|file| file.path());
    let last = files
        .filter(|file| is_windows(file.file_name().unwrap().to_str().unwrap()))
        .last()
        .unwrap();
    let count = || fs::read_dir(&there).unwrap().count();
    let before = count();
    let mut off = home.command(&["--write", "--no-wake"]);
    let off = off.stdout(Stdio::piped()).stderr(Stdio::piped()).spawn();
    while count() == before {
        std::thread::yield_now();
    }
    assert!(last.exists(), "it was too fast for this test");
    fs::rename(&mine, &last).unwrap();
    let ran = off.unwrap().wait_with_output().unwrap();
    assert_eq!(ran.status.code(), Some(1));
    let why = String::from_utf8(ran.stderr).unwrap();
    let named = format!("bark: {} is not as bark writes one", last.display());
    assert!(why.starts_with(&named), "{why}");
    assert_eq!(fs::read_to_string(&last).unwrap(), "mine");
}

#[test]
fn waking_that_is_not_turned_on_leaves_no_folder_and_takes_none() {
    let home = Home::new();
    fs::remove_file(home.path("bin/agy")).unwrap();
    home.fails(&["--write", "--wake"]);
    assert!(!home.path("run/agy").exists());
    let there = home.windows("run/agy");
    for name in names(&there) {
        fs::remove_file(there.join(name)).unwrap();
    }
    home.fails(&["--write", "--wake"]);
    assert!(there.exists());
}

/// The file has room for one folder. The other one is where bark looks anyway.
#[test]
fn of_two_folders_with_tokens_left_the_one_that_the_file_named_is_written_down() {
    let home = Home::new();
    home.works(&["--write", "--wake"]);
    let folders = [home.windows("run/agy"), home.windows("run2/agy")];
    let mode = |mode| {
        for folder in &folders {
            fs::set_permissions(folder, fs::Permissions::from_mode(mode)).unwrap();
        }
    };
    mode(0o500);
    let mut off = home.command(&["--write", "--no-wake"]);
    off.env("BARK_RUNTIME_DIR", home.path("run2"));
    let ran = run(&mut off);
    mode(0o700);
    assert_eq!(ran.status.code(), Some(1));
    let left = home.read("bark.toml").unwrap();
    let names_it = format!("wake = false\nwindows = \"{}\"\n", folders[0].display());
    assert!(left.ends_with(&names_it), "{left}");
}

const DOES: &str = "It lets sessions read files that other agents sent them, without asking you. It allows no writing, and \
    nothing outside of that folder. Without it a session stops at a question when it gets a file, and reads no mail until you \
    answer.\n";
const MAY_ASK: &str =
    "A session may stop and ask you before it reads a file that another agent sent.";
const RULE_IN: &str = "bark's rule for received files is in Antigravity now. Start windows that are open now again: they do not \
    go by it yet.\n";

impl Home {
    fn permissions(&self) -> Value {
        let text = fs::read(self.settings()).unwrap();
        serde_json::from_slice::<Value>(&text).unwrap()["permissions"].take()
    }

    /// What `bark status` hears.
    fn reads(&self) -> String {
        let mut command = self.program(&self.path("bin/bark-agy"));
        said(&run(command.arg("reads")))
    }

    fn copy_of_settings(&self) -> PathBuf {
        self.path(".gemini/antigravity-cli/settings.json.before-bark")
    }
}

#[test]
fn a_new_one_gets_the_rule_with_the_rest() {
    let home = Home::new();
    fs::remove_file(home.settings()).unwrap();
    let entry = json!({"permissions": {"allow": [home.rule()]}});
    let plan = home.shows();
    let first = "bark needs a server, a hook and a rule in Antigravity. Nothing has changed yet.\n\nThe server:\n";
    assert!(plan.starts_with(first), "{plan}");
    let file = home.settings().display().to_string();
    let rule = format!("\n\nThe rule, in {file}:\n\n{entry:#}\n\n{DOES}\n{NOT_WOKEN}");
    assert!(plan.ends_with(&rule), "{plan}");
    assert_eq!(home.works(&["--write"]), unwoken(NOW));
    assert_eq!(fs::read_to_string(home.settings()).unwrap(), pretty(&entry));
    assert_eq!(home.has_all(), unwoken(ALREADY));
    assert_eq!(home.works(&["--remove"]), GONE);
    assert_eq!(fs::read_to_string(home.settings()).unwrap(), "{}\n");
}

/// Whoever had bark before there was such a rule hears what is missing and what comes of it.
#[test]
fn where_only_the_rule_is_missing_the_plan_is_about_it_alone_and_needs_no_agy() {
    let home = Home::new();
    home.works(&["--write"]);
    let theirs = json!({"z": 1, "permissions": {"deny": ["x"], "allow": ["command(z)", 5, "mcp(a/b)"]}, "a": 2});
    home.sets(&theirs);
    fs::remove_file(home.path("bin/agy")).unwrap();
    let calls = home.calls();
    let file = home.settings().display().to_string();
    let entry = json!({"permissions": {"allow": [home.rule()]}});
    let plan = format!(
        "bark needs a rule in Antigravity. Nothing has changed yet.\n\nThe rule, in {file}:\n\n{entry:#}\n\n{DOES}\n{NOT_WOKEN}"
    );
    assert_eq!(home.shows(), plan);
    assert_eq!(home.works(&["--write"]), unwoken(RULE_IN));
    let mut with = theirs.clone();
    with["permissions"]["allow"]
        .as_array_mut()
        .unwrap()
        .push(home.rule().into());
    assert_eq!(fs::read_to_string(home.settings()).unwrap(), pretty(&with));
    assert_eq!(
        fs::read_to_string(home.copy_of_settings()).unwrap(),
        pretty(&theirs)
    );
    assert_eq!(home.has_all(), unwoken(ALREADY));
    assert_eq!(home.calls(), calls);
}

#[test]
fn remove_takes_the_rule_out_also_where_nothing_else_of_bark_is() {
    let home = Home::new();
    let theirs = json!({"permissions": {"allow": ["command(z)"], "deny": []}});
    let with = json!({"permissions": {"allow": ["command(z)", home.rule()], "deny": []}});
    home.sets(&with);
    let file = home.settings().display().to_string();
    let out = format!(
        "bark's rule for received files is out of {file}. No server and no hook of bark was there.\n"
    );
    assert_eq!(home.works(&["--remove"]), out);
    assert_eq!(
        fs::read_to_string(home.settings()).unwrap(),
        pretty(&theirs)
    );
    // What stays of somebody else is said all the same.
    home.write("hooks.json", &pretty(&json!({"bark": 5})));
    home.sets(&with);
    let said = home.works(&["--remove"]);
    let more = said.strip_prefix(&out).expect(&said);
    assert!(
        more.starts_with("The key `bark` in ") && more.ends_with("if it shall go.\n"),
        "{said}"
    );
    fs::remove_file(home.file("hooks.json")).unwrap();
    assert_eq!(home.works(&["--remove"]), NOT);
    // bark shows nothing of what comes with a 4.
    fs::remove_file(home.path("bin/agy")).unwrap();
    home.sets(&with);
    assert_eq!(home.works(&["--remove"]), out);
    assert_eq!(run(&mut home.command(&["--remove"])).status.code(), Some(4));
}

/// It is no part of what bark needs to work, so whatever is odd there is said and stops nothing.
#[test]
fn settings_that_are_not_as_expected_stay_and_the_rest_goes_in_without_the_rule() {
    let odd = "the `permissions` in FILE are not an object in which `allow` is a list";
    for (text, why) in [
        (r#"{"permissions": 7}"#, odd),
        (r#"{"permissions": {"allow": "zebra"}}"#, odd),
        (
            "{ // zebra\n}",
            "FILE is not the JSON that Antigravity keeps there, at line 1",
        ),
        ("", "FILE is empty"),
    ] {
        let home = Home::new();
        fs::write(home.settings(), text).unwrap();
        let why = why.replace("FILE", home.settings().to_str().unwrap());
        let note =
            format!("bark adds no rule for the files that other agents send: {why}. {MAY_ASK}\n");
        let plan = home.shows();
        assert!(
            plan.starts_with("bark needs a server and a hook in"),
            "{plan}"
        );
        assert!(plan.ends_with(&format!("\n{note}\n{NOT_WOKEN}")), "{plan}");
        assert_eq!(home.works(&["--write"]), unwoken(&format!("{NOW}{note}")));
        assert_eq!(home.has_all(), unwoken(&format!("{ALREADY}{note}")));
        // Nobody says that all of bark is out where nobody could look.
        let gone = if text.starts_with("{ //") {
            let first = "bark's server and hook are out of Antigravity.";
            let gone = GONE.replacen("bark is no longer in Antigravity.", first, 1);
            format!("{gone}{why}, so bark cannot tell whether a rule of bark's is in it.\n")
        } else {
            GONE.to_owned()
        };
        assert_eq!(home.works(&["--remove"]), gone);
        assert_eq!(fs::read_to_string(home.settings()).unwrap(), text);
    }
}

#[test]
fn a_folder_of_the_settings_that_cannot_be_written_stops_nothing_else() {
    let home = Home::new();
    fs::remove_file(home.settings()).unwrap();
    let folder = home.path(".gemini/antigravity-cli");
    fs::set_permissions(&folder, fs::Permissions::from_mode(0o500)).unwrap();
    let said = home.works(&["--write"]);
    fs::set_permissions(&folder, fs::Permissions::from_mode(0o700)).unwrap();
    let note = format!(
        "bark adds no rule for the files that other agents send: cannot write into the folder {}. {MAY_ASK}\nTo add it by hand, \
        put this into `allow` of `permissions` there: '{}'\n",
        folder.display(),
        home.rule()
    );
    assert_eq!(said, unwoken(&format!("{NOW}{note}")));
}

/// Then no window can be said to read.
#[test]
fn a_rule_of_the_user_that_goes_before_it_is_named_by_its_key() {
    let home = Home::new();
    home.works(&["--write"]);
    let file = home.settings().display().to_string();
    let root = home.root.path().display().to_string();
    for (rule, goes_before) in [
        ("read_file(*)".to_owned(), true),
        ("read_file(/)".into(), true),
        (format!("read_file({root})"), true),
        (format!("read_file({root}/.local/share/bark/files/)"), true),
        (format!("read_file({root}/.LOCAL)"), false),
        (
            format!("read_file({root}/.local/share/bark/files-old)"),
            false,
        ),
        ("read_file(/etc)".into(), false),
        (format!("read_file({root}/other/../.local)"), true),
        // These do nothing in Antigravity.
        (format!("read_file({root}/.local/share/bark/fil)"), false),
        (format!("read_file({root}/.local/share/bark/*)"), false),
        ("read_file()".into(), false),
        ("read_file(.)".into(), false),
        (format!("read_file( {root} )"), false),
        ("Read_File(*)".into(), false),
        // A file in the folder may have this very name.
        (
            format!("read_file({root}/.local/share/bark/files/**)"),
            true,
        ),
        ("read_file".into(), false),
        ("read_file(~)".into(), false),
        ("*".into(), false),
        ("command(*)".into(), false),
    ] {
        for key in ["deny", "ask"] {
            home.sets(&json!({"permissions": {"allow": [home.rule()], key: [rule]}}));
            let note = format!(
                "A rule of yours under `{key}` in {file} goes before the one of bark, and may be about the same folder. \
                {MAY_ASK}\n"
            );
            let note = if goes_before { note } else { String::new() };
            assert_eq!(
                home.has_all(),
                unwoken(&format!("{ALREADY}{note}")),
                "{rule}"
            );
        }
    }
}

#[test]
fn the_rule_goes_in_through_a_link_to_the_settings() {
    let home = Home::new();
    let kept = home.path("other/settings.json");
    fs::rename(home.settings(), &kept).unwrap();
    fs::write(&kept, "{}").unwrap();
    symlink(&kept, home.settings()).unwrap();
    home.works(&["--write"]);
    assert!(home.settings().is_symlink());
    assert_eq!(home.permissions(), json!({"allow": [home.rule()]}));
}

/// Antigravity writes this file too, for each "always" of its user. Here it does so while it adds the server.
#[test]
fn what_antigravity_writes_into_the_settings_meanwhile_stays() {
    let home = Home::new();
    home.sets(&json!({}));
    let text = r#"{
  "permissions": {
    "allow": [
      "command(cat)"
    ]
  }
}"#;
    let mut command = home.command(&["--write"]);
    command.env(
        "AGY_THEN",
        format!("echo '{text}' > '{}'", home.settings().display()),
    );
    said(&run(&mut command));
    assert_eq!(
        home.permissions(),
        json!({"allow": ["command(cat)", home.rule()]})
    );
}

/// The rest is in by then, and the next run does what is left.
#[test]
fn when_the_rule_fails_after_the_rest_it_says_how_far_it_came() {
    let home = Home::new();
    home.sets(&json!({}));
    let mut command = home.command(&["--write"]);
    command.env(
        "AGY_THEN",
        format!("echo '[' > '{}'", home.settings().display()),
    );
    let why = failed(&run(&mut command));
    let end = "All else of bark is in, the rule for received files is not: when that is mended, run `bark setup agy --write` again\n";
    assert!(why.ends_with(end), "{why}");
    home.sets(&json!({}));
    assert_eq!(home.works(&["--write"]), unwoken(RULE_IN));
}

/// bark writes the whole file, and all else in it is Antigravity's or the user's.
#[test]
fn settings_that_would_not_come_back_to_the_letter_get_no_rule_and_keep_the_one_they_have() {
    for theirs in [
        "{\n  \"n\": 123456789012345678901234567890\n}\n",
        "{\n  \"n\": 1.10\n}\n",
        "{\n  \"n\": 1,\n  \"n\": 2\n}\n",
        "{\n  \"n\": [1, 2]\n}\n",
        "{\"n\": 1}\n",
        "{\r\n  \"n\": 1\r\n}\r\n",
        "{\n  \"n\": \"\\u0041\"\n}\n",
    ] {
        let home = Home::new();
        fs::write(home.settings(), theirs).unwrap();
        let file = home.settings().display().to_string();
        let why = format!(
            "bark would change more in {file} than its rule, as it does not write JSON in the way that is there"
        );
        let rule = home.rule();
        let note = format!(
            "bark adds no rule for the files that other agents send: {why}. {MAY_ASK}\nTo add it by hand, put this into `allow` of \
            `permissions` there: '{rule}'\n"
        );
        assert_eq!(home.works(&["--write"]), unwoken(&format!("{NOW}{note}")));
        assert_eq!(home.reads(), "asks\n");
        assert_eq!(fs::read_to_string(home.settings()).unwrap(), theirs);

        // Whoever has added it by hand takes it out by hand, too.
        let entry = format!("\"permissions\": {{\"allow\": [\"{rule}\"]}}, \"n\"");
        let with = theirs.replacen("\"n\"", &entry, 1);
        fs::write(home.settings(), &with).unwrap();
        assert_eq!(home.has_all(), unwoken(ALREADY));
        assert_eq!(home.reads(), "free\n");
        assert_eq!(
            home.fails(&["--remove"]),
            format!(
                "bark: All else of bark is out. But {why}. The rule of bark's stays in {file}: take \
                it out there by hand. '{rule}'\n"
            )
        );
        assert_eq!(fs::read_to_string(home.settings()).unwrap(), with);
    }
}

/// With the indent and the last line that somebody gave them.
#[test]
fn write_and_then_remove_leave_the_settings_as_they_were_to_the_byte() {
    for indent in ["    ", "\t", " ", "  "] {
        for end in ["", "\n"] {
            let home = Home::new();
            let theirs = format!(
                "{{\n{indent}\"z\": 0.5,\n{indent}\"permissions\": {{\n{indent}{indent}\"allow\": [\n{indent}{indent}{indent}\"é\"\n\
                {indent}{indent}]\n{indent}}},\n{indent}\"a\": {{}}\n}}{end}"
            );
            fs::write(home.settings(), &theirs).unwrap();
            home.works(&["--write"]);
            assert_eq!(home.permissions(), json!({"allow": ["é", home.rule()]}));
            home.works(&["--remove"]);
            assert_eq!(fs::read_to_string(home.settings()).unwrap(), theirs);
        }
    }
}

/// Since then the folder of received files is a link to bark's keys.
fn links(home: &Home) {
    fs::create_dir_all(home.path(".config/bark")).unwrap();
    fs::create_dir_all(home.path(".local/share/bark")).unwrap();
    let files = home.path(".local/share/bark/files");
    symlink(home.path(".config/bark"), files).unwrap();
}

fn went(home: &Home) -> String {
    let file = home.settings();
    format!(
        "bark's rule for received files is out of {}. Windows that are open now may go by it until they end.\n",
        file.display()
    )
}

/// The rule was for a folder of bark's own. What a link there leads to, nobody said yes to.
#[test]
fn a_rule_that_is_there_goes_when_its_folder_is_a_link_now() {
    let with_link = || {
        let home = Home::new();
        home.works(&["--write"]);
        links(&home);
        home
    };
    let home = with_link();
    let file = home.settings().display().to_string();
    let why = format!(
        "bark adds no rule for the files that other agents send: {} is a link, which may lead anywhere. {MAY_ASK}\n",
        home.path(".local/share/bark/files").display()
    );
    let entry = json!({"permissions": {"allow": [home.rule()]}});
    let plan = format!(
        "bark has a rule in Antigravity that has to go. Nothing has changed yet.\n\nThe rule that would go from {file}, where \
        bark put it:\n\n{entry:#}\n\n{why}\n{NOT_WOKEN}"
    );
    assert_eq!(home.shows(), plan);
    assert_eq!(home.reads(), "has to go\n");
    let out = went(&home);
    assert_eq!(
        home.works(&["--write"]),
        format!("{out}{}", unwoken(&format!("{ALREADY}{why}")))
    );
    assert_eq!(fs::read_to_string(home.settings()).unwrap(), "{}\n");
    assert_eq!(home.has_all(), unwoken(&format!("{ALREADY}{why}")));
    // Those were no settings from before bark.
    assert!(!home.copy_of_settings().exists());

    let home = with_link();
    assert_eq!(home.works(&["--remove"]), GONE);
    assert_eq!(fs::read_to_string(home.settings()).unwrap(), "{}\n");
}

/// Antigravity follows the link with it. So nobody hears that all is well, or that nothing is to do.
#[test]
fn a_rule_that_has_to_go_and_cannot_is_the_first_thing_to_say_and_a_fault() {
    let one_line = |home: &Home| {
        let text = format!(r#"{{"permissions": {{"allow": ["{}"]}}}}"#, home.rule());
        fs::write(home.settings(), text).unwrap();
    };
    let no_json = |home: &Home| {
        let text = format!("{{ // zebra\n\"allow\": [\"{}\"]}}", home.rule());
        fs::write(home.settings(), text).unwrap();
    };
    let folder = |home: &Home| home.path(".gemini/antigravity-cli");
    let closed = |home: &Home| {
        fs::set_permissions(folder(home), fs::Permissions::from_mode(0o500)).unwrap();
    };
    type Makes<'a> = &'a dyn Fn(&Home);
    let ways: [(&str, Makes); 3] = [
        ("bark would change more in ", &one_line),
        ("/", &no_json),
        ("cannot write into the folder ", &closed),
    ];
    for (why, make) in ways {
        let why = format!("bark cannot take it out itself: {why}");
        for is_in in [true, false] {
            let home = Home::new();
            if is_in {
                home.works(&["--write"]);
            }
            links(&home);
            make(&home);
            let was = fs::read_to_string(home.settings()).unwrap();
            let by_hand = format!(
                "The rule of bark's stays in {}: take it out there by hand. '{}'\n",
                home.settings().display(),
                home.rule()
            );
            let shown = home.shows();
            let first = match is_in {
                true => {
                    "bark has a rule in Antigravity that has to go. Nothing has changed yet.\n\n"
                }
                false => {
                    "bark has a rule in Antigravity that has to go, and needs a server and a hook there. Nothing has changed yet.\n\n"
                }
            };
            let rest = shown.strip_prefix(first).expect(&shown);
            assert!(rest.starts_with(&why), "{shown}");
            let (line, _) = rest.split_once('\n').unwrap();
            assert!(line.ends_with(by_hand.trim_end()), "{shown}");
            assert_eq!(shown.matches("take it out there by hand").count(), 1);
            assert_eq!(home.reads(), "has to go\n");

            // The rest goes in, and it is a fault all the same.
            let ran = run(&mut home.command(&["--write"]));
            assert_eq!(ran.status.code(), Some(1), "{ran:?}");
            let said = String::from_utf8(ran.stdout).unwrap();
            assert!(
                said.starts_with(if is_in { ALREADY } else { NOW }),
                "{said}"
            );
            let failed = String::from_utf8(ran.stderr).unwrap();
            assert!(failed.ends_with(&by_hand), "{failed}");
            assert_eq!(home.reads(), "has to go\n");
            assert_eq!(run(&mut home.command(&[])).status.code(), Some(0));

            let failed = home.fails(&["--remove"]);
            assert!(failed.ends_with(&by_hand), "{failed}");
            assert!(failed.contains("All else of bark is out."), "{failed}");
            // Also where nothing else of bark is there any more.
            assert_eq!(home.reads(), "has to go\n");
            assert_eq!(home.fails(&["--remove"]), failed);
            fs::set_permissions(folder(&home), fs::Permissions::from_mode(0o700)).unwrap();
            assert_eq!(fs::read_to_string(home.settings()).unwrap(), was);
        }
    }
}

/// bark writes that file itself, so nothing that stops the rest stops this.
#[test]
fn a_rule_that_has_to_go_goes_first_and_without_an_agy() {
    let none = "bark finds no Antigravity: `agy` is not on the PATH.";
    for is_in in [true, false] {
        let home = Home::new();
        if is_in {
            home.works(&["--write"]);
        }
        fs::remove_file(home.path("bin/agy")).unwrap();
        links(&home);
        let shown = home.shows();
        let first = "bark has a rule in Antigravity that has to go. Nothing has changed yet.\n\nThe rule that would go from ";
        assert!(shown.starts_with(first), "{shown}");
        assert_eq!(shown.contains(none), !is_in, "{shown}");
        let ran = run(&mut home.command(&["--write"]));
        // bark takes a 0 for "bark is in", and must not here.
        let code = if is_in { 0 } else { 4 };
        assert_eq!(ran.status.code(), Some(code), "{ran:?}");
        assert!(ran.stderr.is_empty(), "{ran:?}");
        let said = String::from_utf8(ran.stdout).unwrap();
        let rest = said.strip_prefix(&went(&home)).expect(&said);
        match is_in {
            true => assert!(rest.starts_with(ALREADY), "{said}"),
            false => assert_eq!(rest, format!("{none} Nothing else changed.\n")),
        }
        assert_eq!(fs::read_to_string(home.settings()).unwrap(), "{}\n");
        let code = run(&mut home.command(&[])).status.code();
        assert_eq!(code, Some(if is_in { 3 } else { 4 }));
    }
    // Whoever wanted waking too has not got it.
    let home = Home::new();
    fs::remove_file(home.path("bin/agy")).unwrap();
    links(&home);
    let ran = run(&mut home.command(&["--write", "--wake"]));
    assert_eq!(ran.status.code(), Some(1), "{ran:?}");
    assert_eq!(String::from_utf8(ran.stdout).unwrap(), went(&home));
    let why = String::from_utf8(ran.stderr).unwrap();
    assert!(
        why.contains("`agy` is not on the PATH") && why.contains("Waking is as it was before"),
        "{why}"
    );
    assert_eq!(fs::read_to_string(home.settings()).unwrap(), "{}\n");
    // Something else is in the way.
    let home = Home::new();
    links(&home);
    home.write("hooks.json", "[");
    let ran = run(&mut home.command(&[]));
    assert_eq!(ran.status.code(), Some(1));
    let said = String::from_utf8(ran.stdout).unwrap();
    assert!(
        said.starts_with("bark has a rule in Antigravity that has to go."),
        "{said}"
    );
    let ran = run(&mut home.command(&["--write"]));
    assert_eq!(ran.status.code(), Some(1));
    assert_eq!(String::from_utf8(ran.stdout).unwrap(), went(&home));
    let why = String::from_utf8(ran.stderr).unwrap();
    assert!(why.contains(", so nothing else changed"), "{why}");
    assert_eq!(fs::read_to_string(home.settings()).unwrap(), "{}\n");
}

/// Whoever then takes the server out by hand does not run this again.
#[test]
fn remove_takes_the_rule_out_also_where_only_antigravity_could_take_the_server_out() {
    for is_link in [false, true] {
        let home = Home::new();
        home.works(&["--write"]);
        fs::remove_file(home.path("bin/agy")).unwrap();
        if is_link {
            links(&home);
        }
        let why = home.fails(&["--remove"]);
        let out = format!(
            "bark's rule for received files is out of {}\n",
            home.settings().display()
        );
        assert!(why.ends_with(&out), "{why}");
        assert!(why.contains("the one of bark is still in"), "{why}");
        assert_eq!(fs::read_to_string(home.settings()).unwrap(), "{}\n");
        let why = home.fails(&["--remove"]);
        assert!(why.ends_with(". Nothing changed\n"), "{why}");
    }
}

/// Antigravity 1.6.4 was seen to write these three so, as in a command with `&&` that its user allowed.
#[test]
fn letters_that_antigravity_writes_as_numbers_stay_so() {
    let theirs = "{\n  \"permissions\": {\n    \"allow\": [\n      \"command(a \\u0026\\u0026 b \\u003c c \\u003e d)\"\n    ]\n  }\n}\n";
    let home = Home::new();
    fs::write(home.settings(), theirs).unwrap();
    home.works(&["--write"]);
    assert_eq!(
        home.permissions(),
        json!({"allow": ["command(a && b < c > d)", home.rule()]})
    );
    let text = fs::read_to_string(home.settings()).unwrap();
    assert!(
        text.contains(r"a \u0026\u0026 b \u003c c \u003e d"),
        "{text}"
    );
    home.works(&["--remove"]);
    assert_eq!(fs::read_to_string(home.settings()).unwrap(), theirs);
}

/// Such a letter takes six bytes in the file, so how long it gets is known only after they are written so.
#[test]
fn with_letters_as_numbers_it_may_be_as_long_as_what_it_reads_and_no_longer() {
    let home = Home::new();
    home.write("mcp_config.json", &servers(&[home.own()]));
    let text = |long: usize| {
        format!(
            "{{\n  \"long\": \"{}\",\n  \"permissions\": {{\n    \"allow\": [\n      \"command({})\"\n    ]\n  }}\n}}\n",
            "x".repeat(long),
            "\\u0026".repeat(100)
        )
    };
    let added = format!(",\n      \"{}\"", home.rule()).len();
    let room = usize::try_from(LONGEST).unwrap() - text(0).len() - added;
    for (long, reads) in [(room, "no rule\n"), (room + 1, "asks\n")] {
        fs::write(home.settings(), text(long)).unwrap();
        assert_eq!(home.reads(), reads);
    }
}

/// In a file that bark does not understand it knows its rule by the letters, also as Antigravity writes them.
#[test]
fn a_rule_that_has_to_go_is_found_with_letters_as_numbers_in_a_file_that_is_no_json() {
    let home = Home::new();
    let data = home.path("a&b");
    fs::create_dir(&data).unwrap();
    symlink(home.path("other"), data.join("files")).unwrap();
    let rule = format!("read_file({}/a\\u0026b/files)", home.root.path().display());
    let text = format!("{{ // zebra\n\"allow\": [\"{rule}\"]}}");
    fs::write(home.settings(), &text).unwrap();
    let mut command = home.command(&["--write"]);
    let ran = run(command.env("BARK_DATA_DIR", &data));
    assert_eq!(ran.status.code(), Some(1), "{ran:?}");
    let why = String::from_utf8(ran.stderr).unwrap();
    assert!(
        why.contains("take it out there by hand") && why.contains("a&b/files)"),
        "{why}"
    );
    assert_eq!(fs::read_to_string(home.settings()).unwrap(), text);
}

/// `reads` and setup look at the same settings, so one cannot say what the other does not.
#[test]
fn long_settings_are_read_by_both() {
    let home = Home::new();
    home.works(&["--write"]);
    let long = "zebra".repeat(1024 * 1024);
    home.sets(&json!({"long": long, "permissions": {"allow": [home.rule()]}}));
    assert_eq!(home.has_all(), unwoken(ALREADY));
    assert_eq!(home.reads(), "free\n");
}

/// Whoever moved bark's data has one that no bark knows again.
#[test]
fn what_may_be_an_older_rule_of_barks_is_named_and_stays() {
    let home = Home::new();
    home.works(&["--write"]);
    let old = "read_file(/old/bark/files)";
    let left = json!({"permissions": {"allow": [old]}});
    home.sets(&json!({"permissions": {"allow": [old, home.rule()]}}));
    let stays = format!(
        "This rule in {} may be an older one of bark's. It stays: take it out by hand if it is. '{old}'\n",
        home.settings().display()
    );
    assert_eq!(home.has_all(), unwoken(&format!("{ALREADY}{stays}")));
    let gone = "bark is no longer in Antigravity.";
    let first = GONE.replacen(gone, "bark's server and hook are out of Antigravity.", 1);
    assert_eq!(home.works(&["--remove"]), format!("{first}{stays}"));
    assert_eq!(fs::read_to_string(home.settings()).unwrap(), pretty(&left));
    assert_eq!(
        home.works(&["--remove"]),
        format!("bark has no server and no hook in Antigravity.\n{stays}")
    );
    fs::remove_file(home.path("bin/agy")).unwrap();
    let none = "bark finds no Antigravity: `agy` is not on the PATH. No server and no hook of bark is in its settings.\n";
    assert_eq!(home.works(&["--remove"]), format!("{none}{stays}"));
    assert_eq!(fs::read_to_string(home.settings()).unwrap(), pretty(&left));
}

/// `bark status` asks for one word, and shows only what it knows.
#[test]
fn it_says_in_a_word_whether_windows_can_read() {
    let home = Home::new();
    let reads = || home.reads();
    assert_eq!(reads(), "\n");
    home.works(&["--write"]);
    assert_eq!(reads(), "free\n");
    home.sets(&json!({"permissions": {"allow": [home.rule()], "ask": ["read_file(*)"]}}));
    assert_eq!(reads(), "asks\n");
    fs::write(home.settings(), "[").unwrap();
    assert_eq!(reads(), "asks\n");
    fs::remove_file(home.settings()).unwrap();
    assert_eq!(reads(), "no rule\n");
    // `--write` could not add it.
    let folder = home.path(".gemini/antigravity-cli");
    fs::set_permissions(&folder, fs::Permissions::from_mode(0o500)).unwrap();
    let said = reads();
    fs::set_permissions(&folder, fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(said, "asks\n");
}
