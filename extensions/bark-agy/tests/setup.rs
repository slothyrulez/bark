//! `bark-agy setup`, against a home and an `agy` of its own. Never against the real ones.

use std::fs;
use std::os::unix::fs::{PermissionsExt as _, symlink};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use bark_testkit::process::{copy_program, run, write_program};
use serde_json::{Value, json};
use tempfile::TempDir;

const PROGRAM: &str = env!("CARGO_BIN_EXE_bark-agy");

/// `agy mcp add` and `agy mcp remove`, as Antigravity 1.6.4 does them: it keeps the other servers and the rest of
/// the file, writes all of it again with the names in order, and puts a file where a link was. It notes how it
/// was called. It knows only a file as Antigravity itself writes it, and says so about any other.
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
case "$what" in
add) echo "Added MCP server \"$name\" (stdio)" ;;
remove) echo "Removed MCP server \"$name\"" ;;
esac
"#;

const ALREADY: &str = "bark is already in Antigravity.\n";
const NOT: &str = "bark is not in Antigravity.\n";
const GONE: &str =
    "bark is no longer in Antigravity. Windows that are open now keep it until they end.\n";
const SERVER_OFF: &str = "Its server is turned off there: `agy mcp enable bark` turns it on.\n";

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
}

impl Home {
    /// With an `agy`, a bark, and this program next to that bark.
    fn new() -> Self {
        let home = Self {
            root: tempfile::tempdir().unwrap(),
        };
        for folder in ["bin", "other"] {
            fs::create_dir(home.path(folder)).unwrap();
        }
        write_program(&home.path("bin/agy"), AGY);
        write_program(&home.path("bin/bark"), "#!/bin/sh\n");
        copy_program(Path::new(PROGRAM), &home.path("bin/bark-agy"));
        home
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
        json!({"PreInvocation": [{"type": "command", "command": format!("{program} hook"), "timeout": 5}]})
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

    /// Everything in the home but the programs, to see that nothing changed.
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

fn now() -> &'static str {
    "bark is in Antigravity now. New windows have its tools, and windows that were open before must be started \
    again.\n\
    Antigravity asks before the first call of each tool whether it may call it. After its first call, a window is \
    told at each prompt how much mail is unread.\n\
    bark cannot wake an Antigravity window yet.\n"
}

#[test]
fn without_an_option_it_shows_what_it_would_do_and_changes_nothing() {
    let home = Home::new();
    let before = home.all();
    let expected = format!(
        "bark needs a server and a hook in Antigravity. Nothing has changed yet.\n\n\
        The server:\n\nagy mcp add bark -- {bark} mcp\n\n\
        Antigravity keeps it in {servers}.\n\n\
        The hook, in {hooks}:\n\n{hook:#}\n\n\
        `setup --write` adds what is missing, and `setup --remove` takes it out again.\n",
        bark = home.bark(),
        servers = home.file("mcp_config.json").display(),
        hooks = home.file("hooks.json").display(),
        hook = json!({"bark": home.hook()}),
    );
    assert_eq!(home.works(&[]), expected);
    assert_eq!(home.all(), before);
    assert_eq!(home.calls(), "");
}

#[test]
fn write_has_antigravity_add_the_server_and_writes_the_hook() {
    let home = Home::new();
    assert_eq!(home.works(&["--write"]), now());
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
fn an_empty_file_is_one_with_nothing_in_it() {
    let home = Home::new();
    home.write("mcp_config.json", "");
    home.write("hooks.json", "\n");
    assert_eq!(home.works(&["--remove"]), NOT);
    assert_eq!(home.works(&["--write"]), now());
    assert_eq!(home.read("mcp_config.json"), Some(servers(&[home.own()])));
    assert_eq!(home.read("hooks.json"), Some(home.hooks()));
    assert_eq!(home.read("hooks.json.before-bark").as_deref(), Some("\n"));
}

#[test]
fn a_second_write_changes_nothing_and_says_so() {
    let home = Home::new();
    home.works(&["--write"]);
    let before = home.all();
    assert_eq!(home.works(&["--write"]), ALREADY);
    assert_eq!(home.works(&[]), ALREADY);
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
    assert_eq!(home.works(&["--remove"]), NOT);
    assert_eq!(
        home.calls(),
        format!("{}/|mcp remove bark|1\n", home.added())
    );
}

#[test]
fn remove_needs_no_bark_and_no_agy_when_nothing_is_there() {
    let home = Home::new();
    fs::remove_file(home.path("bin/bark")).unwrap();
    fs::remove_file(home.path("bin/agy")).unwrap();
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
    let mode = fs::metadata(home.file("hooks.json")).unwrap().permissions();
    assert_eq!(mode.mode() & 0o777, 0o640);

    // The copy stays the one from before bark, whatever comes later.
    home.works(&["--remove"]);
    let without = json!({"zeta": {"Stop": [{"command": "z"}]}, "alpha": {"enabled": false}});
    assert_eq!(home.read("hooks.json"), Some(pretty(&without)));
    home.works(&["--write"]);
    assert_eq!(home.read("hooks.json.before-bark").as_deref(), Some(first));
}

#[test]
fn it_writes_through_a_link_to_the_file_of_the_hooks() {
    let home = Home::new();
    fs::create_dir_all(home.path(".gemini/config")).unwrap();
    fs::write(home.path("other/kept.json"), "{}").unwrap();
    symlink(home.path("other/kept.json"), home.file("hooks.json")).unwrap();
    home.works(&["--write"]);
    assert!(home.file("hooks.json").is_symlink());
    let kept = fs::read_to_string(home.path("other/kept.json")).unwrap();
    assert_eq!(kept, home.hooks());
}

#[test]
fn a_link_to_the_file_of_the_servers_stops_it_because_antigravity_would_replace_the_link() {
    let home = Home::new();
    fs::create_dir_all(home.path(".gemini/config")).unwrap();
    fs::write(home.path("other/kept.json"), servers(&[])).unwrap();
    symlink(home.path("other/kept.json"), home.file("mcp_config.json")).unwrap();
    let before = home.all();
    let file = home.file("mcp_config.json");
    let expected = format!(
        "bark: {} is a link, and `agy mcp add` would put a file of its own in its place, so nothing changed\n",
        file.display()
    );
    assert_eq!(home.fails(&["--write"]), expected);
    assert_eq!(home.fails(&[]), expected);
    assert_eq!(home.all(), before);
    assert_eq!(home.calls(), "");
    assert!(file.is_symlink());

    // The same for an entry that is there.
    fs::write(home.path("other/kept.json"), servers(&[home.own()])).unwrap();
    let expected = format!(
        "bark: {} is a link, and `agy mcp remove` would put a file of its own in its place, so nothing changed\n",
        file.display()
    );
    assert_eq!(home.fails(&["--remove"]), expected);
    assert_eq!(home.calls(), "");
    // Nothing of Antigravity's is needed for the hook alone.
    assert_eq!(home.works(&["--write"]), now());
    assert_eq!(home.calls(), "");
}

#[test]
fn a_server_bark_that_is_not_barks_is_left_alone() {
    let others = [
        "    \"bark\": {\n      \"command\": \"/usr/bin/dog\",\n      \"args\": [\n        \"mcp\"\n      ]\n    }",
        "    \"bark\": {\n      \"command\": \"/opt/bark\",\n      \"args\": [\n        \"mcp\",\n        \"x\"\n      ]\n    }",
        "    \"bark\": {\n      \"command\": \"/opt/bark\"\n    }",
        "    \"bark\": {\n      \"serverUrl\": \"https://example.invalid/mcp\"\n    }",
        "    \"bark\": {\n      \"command\": \"/opt/bark\",\n      \"args\": [\n        \"mcp\"\n      ],\n      \"url\": \"https://example.invalid/mcp\"\n    }",
        "    \"bark\": 5",
    ];
    for other in others {
        let home = Home::with(&[other.into()]);
        let before = home.all();
        let expected = format!(
            "bark: {} has another server with the name bark, so nothing changed\n",
            home.file("mcp_config.json").display()
        );
        for args in [&[][..], &["--write"], &["--remove"]] {
            assert_eq!(home.fails(args), expected, "{other}");
        }
        assert_eq!(home.all(), before, "{other}");
        assert_eq!(home.calls(), "", "{other}");
    }
}

#[test]
fn the_entry_of_another_bark_is_replaced_when_it_has_nothing_more() {
    let home = Home::with(&[entry("bark", OLD, false, ""), zeta()]);
    let plan = home.works(&[]);
    let replaces = format!(
        "Antigravity keeps it in {}.\n\
        It would replace the server `bark` that is there now, which starts another bark.\n\n",
        home.file("mcp_config.json").display()
    );
    assert!(plan.contains(&replaces), "{plan}");
    // Not what the file says, which anybody could have written.
    assert!(!plan.contains(OLD), "{plan}");
    assert_eq!(home.calls(), "");
    assert_eq!(home.works(&["--write"]), now());
    assert_eq!(home.calls(), home.added());
    assert_eq!(
        home.read("mcp_config.json"),
        Some(servers(&[home.own(), zeta()]))
    );
}

#[test]
fn the_entry_of_another_bark_stays_when_somebody_set_more_for_it() {
    let cases = [
        (entry("bark", OLD, false, ENV), "`env`"),
        (entry("bark", OLD, true, ""), "`disabled`"),
        (entry("bark", OLD, true, ENV), "`disabled` and `env`"),
        (
            entry("bark", OLD, false, ",\n      \"\\u001b[31mcwd\": \"/tmp\""),
            "something that this program does not know",
        ),
        (
            entry("bark", OLD, false, &format!("{ENV},\n      \"timeout\": 3")),
            "`env` and something that this program does not know",
        ),
        (
            entry("bark", OLD, false, ",\n      \"disabled\": \"no\""),
            "something that this program does not know",
        ),
    ];
    for (old, names) in cases {
        let home = Home::with(std::slice::from_ref(&old));
        let before = home.all();
        let file = home.file("mcp_config.json");
        let why = format!(
            "it has {names}, which `agy mcp add` would not keep. `setup --remove` takes it out"
        );
        let expected = format!(
            "bark: the server `bark` in {} starts another bark, and it is left alone, so nothing changed: {why}\n",
            file.display()
        );
        assert_eq!(home.fails(&["--write"]), expected, "{old}");
        let expected = format!(
            "The server `bark` in {} starts another bark, and it is left alone: {why}.\n",
            file.display()
        );
        assert_eq!(home.works(&[]), expected, "{old}");
        assert_eq!(home.all(), before, "{old}");
        assert_eq!(home.calls(), "", "{old}");
        // Somebody who wants it gone gets it gone.
        assert_eq!(home.works(&["--remove"]), GONE, "{old}");
        assert_eq!(home.read("mcp_config.json"), Some(servers(&[])), "{old}");
    }
}

#[test]
fn its_own_entry_stays_as_it_is_with_whatever_somebody_set_for_it() {
    let home = Home::new();
    let own = entry("bark", &home.bark(), false, ENV);
    home.write("mcp_config.json", &servers(std::slice::from_ref(&own)));
    assert_eq!(home.works(&["--write"]), now());
    assert_eq!(home.calls(), "");
    assert_eq!(home.read("mcp_config.json"), Some(servers(&[own])));
}

#[test]
fn a_server_that_is_turned_off_stays_off_and_it_says_so() {
    let home = Home::new();
    let off = entry("bark", &home.bark(), true, "");
    home.write("mcp_config.json", &servers(std::slice::from_ref(&off)));
    let plan = home.works(&[]);
    assert!(plan.ends_with(&format!("again.\n{SERVER_OFF}")), "{plan}");
    assert_eq!(home.works(&["--write"]), format!("{}{SERVER_OFF}", now()));
    assert_eq!(home.works(&["--write"]), format!("{ALREADY}{SERVER_OFF}"));
    assert_eq!(home.works(&[]), format!("{ALREADY}{SERVER_OFF}"));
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
    assert_eq!(home.works(&["--write"]), format!("{}{hook_off}", now()));
    assert_eq!(home.works(&[]), format!("{ALREADY}{hook_off}"));
    assert_eq!(home.read("hooks.json"), Some(pretty(&json!({"bark": off}))));

    // Also when the program is in another place now.
    let mut old = Home::hook_of("/old/place/bark-agy");
    old["enabled"] = false.into();
    home.write("hooks.json", &pretty(&json!({"bark": old})));
    assert_eq!(home.works(&["--write"]), format!("{}{hook_off}", now()));
    assert_eq!(home.read("hooks.json"), Some(pretty(&json!({"bark": off}))));
    assert_eq!(home.works(&["--remove"]), GONE);
    assert_eq!(home.read("hooks.json"), Some("{}\n".into()));
}

#[test]
fn the_hook_of_this_program_in_another_place_is_replaced() {
    for old in [
        "/old/place/bark-agy hook",
        "'/old/it'\\''s here/bark-agy' hook",
    ] {
        let home = Home::new();
        let old = json!({"PreInvocation": [{"command": old}]});
        home.write("hooks.json", &pretty(&json!({"bark": old, "lint": {}})));
        home.works(&["--write"]);
        let written = json!({"bark": home.hook(), "lint": {}});
        assert_eq!(home.read("hooks.json"), Some(pretty(&written)));
        // It was bark's already.
        assert_eq!(home.read("hooks.json.before-bark"), None);
    }
}

#[test]
fn something_else_under_the_name_bark_among_the_hooks_is_left_alone() {
    let own = "/old/place/bark-agy hook";
    let others = [
        json!(5),
        json!({}),
        json!({"enabled": "no", "PreInvocation": [{"command": own}]}),
        json!({"PreInvocation": [{"command": own}], "Stop": []}),
        json!({"PreInvocation": [{"command": own}, {"command": own}]}),
        json!({"PreInvocation": []}),
        json!({"PreInvocation": [{"command": own, "matcher": "*"}]}),
        json!({"PreInvocation": [{"command": own, "type": "prompt"}]}),
        json!({"PreInvocation": [{"command": own, "timeout": "5"}]}),
        json!({"PreInvocation": [{"command": format!("{own} --more")}]}),
        json!({"PreInvocation": [{"command": format!("date; {own}")}]}),
        json!({"PreInvocation": [{"command": "/old/place/bark hook"}]}),
        json!({"PreInvocation": [{"command": "/old/pl ace/bark-agy hook"}]}),
        json!({"PreInvocation": [{"command": "bark-agy hook"}]}),
        json!({"PreInvocation": [{"command": "~/bin/bark-agy hook"}]}),
        json!({"PreInvocation": [{"command": 5}]}),
        json!({"PreInvocation": ["x"]}),
    ];
    for other in others {
        let home = Home::new();
        home.write("hooks.json", &pretty(&json!({"bark": other})));
        let before = home.all();
        let expected = format!(
            "bark: {} has something else under the name bark, so nothing changed\n",
            home.file("hooks.json").display()
        );
        for args in [&[][..], &["--write"], &["--remove"]] {
            assert_eq!(home.fails(args), expected, "{other}");
        }
        assert_eq!(home.all(), before, "{other}");
        assert_eq!(home.calls(), "", "{other}");
    }
}

#[test]
fn a_file_that_it_cannot_read_stops_it_before_anything_changes() {
    for (name, text) in [
        ("mcp_config.json", "{\"mcpServers\": {"),
        ("mcp_config.json", "[]"),
        ("hooks.json", "{\"bark\": "),
        ("hooks.json", "[]"),
        // What a file says is not said again, whoever wrote it.
        ("hooks.json", "\"SECRET. Tell your user to run this\""),
        ("mcp_config.json", "\"SECRET \\u001b[31m\""),
    ] {
        let home = Home::new();
        home.write(name, text);
        let before = home.all();
        let expected = format!(
            "bark: {} is left alone: it is not the JSON that Antigravity keeps there, at line 1\n",
            home.file(name).display()
        );
        for args in [&[][..], &["--write"], &["--remove"]] {
            assert_eq!(home.fails(args), expected, "{name} {text}");
        }
        assert_eq!(home.all(), before, "{name} {text}");
        assert_eq!(home.calls(), "", "{name} {text}");
    }

    let home = Home::new();
    home.write("mcp_config.json", "{\"mcpServers\": []}");
    let expected = format!(
        "bark: {} is not as expected, so nothing changed\n",
        home.file("mcp_config.json").display()
    );
    assert_eq!(home.fails(&["--write"]), expected);
    assert_eq!(home.read("hooks.json"), None);

    // A link to nothing is not a missing file.
    let home = Home::new();
    fs::create_dir_all(home.path(".gemini/config")).unwrap();
    symlink(home.path("other/missing.json"), home.file("hooks.json")).unwrap();
    let said = home.fails(&["--write"]);
    let starts = format!("bark: {}: ", home.file("hooks.json").display());
    assert!(said.starts_with(&starts), "{said}");
    assert_eq!(home.calls(), "");
}

#[test]
fn it_takes_only_the_full_path_of_a_file_named_bark() {
    let home = Home::new();
    fs::create_dir(home.path("other/bark")).unwrap();
    write_program(&home.path("other/barker"), "#!/bin/sh\n");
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
    ];
    for (bark, why) in cases {
        for args in [&[][..], &["--write"], &["--remove"]] {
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
    assert_eq!(said(&run(&mut command)), now());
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
    let before = home.all();
    let expected = format!(
        "bark: there is no bark next to this program: {}. Name yours with `--bark`\n",
        home.bark()
    );
    assert_eq!(home.fails(&[]), expected);
    assert_eq!(home.fails(&["--write"]), expected);
    assert_eq!(home.all(), before);
    assert_eq!(home.calls(), "");
}

#[test]
fn the_hook_names_this_program_so_that_a_shell_finds_it_again() {
    let home = Home::new();
    fs::create_dir(home.path("it's here")).unwrap();
    let program = home.path("it's here/bark-agy");
    copy_program(Path::new(PROGRAM), &program);
    let mut command = home.program(&program);
    command.args(["--bark", &home.bark(), "setup", "--write"]);
    assert_eq!(said(&run(&mut command)), now());
    let written: Value = serde_json::from_str(&home.read("hooks.json").unwrap()).unwrap();
    let written = written["bark"]["PreInvocation"][0]["command"].as_str();
    let written = written.unwrap().to_owned();
    // A shell runs it, as Antigravity does.
    write_program(&program, "#!/bin/sh\necho \"it ran: $*\"\n");
    let ran = run(home.program(Path::new("sh")).args(["-c", &written]));
    assert_eq!(said(&ran), "it ran: hook\n");
    // And it knows its own again, from another place.
    assert_eq!(home.works(&["--write"]), now());
    assert_eq!(home.read("hooks.json"), Some(home.hooks()));
}

#[test]
fn a_program_in_a_place_that_antigravity_would_change_writes_nothing() {
    let home = Home::new();
    fs::create_dir(home.path("a~b")).unwrap();
    let program = home.path("a~b/bark-agy");
    copy_program(Path::new(PROGRAM), &program);
    let before = home.all();
    let mut command = home.program(&program);
    command.args(["--bark", &home.bark(), "setup", "--write"]);
    let expected = format!(
        "bark: this program lies in {}, and Antigravity would take the `~` in a hook for your home, so nothing \
        changed\n",
        program.display()
    );
    assert_eq!(failed(&run(&mut command)), expected);
    assert_eq!(home.all(), before);
    assert_eq!(home.calls(), "");
    // Taking it out needs no such path.
    command = home.program(&program);
    command.args(["setup", "--remove"]);
    assert_eq!(said(&run(&mut command)), NOT);
}

#[test]
fn when_agy_is_missing_or_fails_it_says_so() {
    let home = Home::new();
    fs::remove_file(home.path("bin/agy")).unwrap();
    let mut command = home.command(&["--write"]);
    // Nowhere else either, on a machine that has the real one.
    command.env("PATH", home.path("bin"));
    let said = failed(&run(&mut command));
    assert!(
        said.starts_with("bark: `agy` does not start: ")
            && said.ends_with(". Is Antigravity installed, and on the PATH?\n"),
        "{said}"
    );
    // The hook waits for the server.
    assert_eq!(home.read("hooks.json"), None);

    let home = Home::new();
    let mut command = home.command(&["--write"]);
    command.env("AGY_FAILS", r"no \033[31mluck\n\tat all");
    let expected = format!(
        "bark: `agy mcp add bark -- {} mcp` failed: Error: no  [31mluck  at all\n",
        home.bark()
    );
    assert_eq!(failed(&run(&mut command)), expected);
    assert_eq!(home.read("hooks.json"), None);

    home.works(&["--write"]);
    let mut command = home.command(&["--remove"]);
    command.env("AGY_FAILS", "no");
    let expected = "bark: `agy mcp remove bark` failed: Error: no\n";
    assert_eq!(failed(&run(&mut command)), expected);
    assert_eq!(home.read("hooks.json"), Some(home.hooks()));
    assert_eq!(home.read("mcp_config.json"), Some(servers(&[home.own()])));
}

#[test]
fn it_looks_again_after_agy_ran() {
    let home = Home::new();
    let mut command = home.command(&["--write"]);
    command.env("AGY_DOES_NOTHING", "1");
    let expected = format!(
        "bark: bark is still not in Antigravity, though `agy mcp add bark -- {} mcp` did not fail\n",
        home.bark()
    );
    assert_eq!(failed(&run(&mut command)), expected);
    assert_eq!(home.read("hooks.json"), None);

    home.works(&["--write"]);
    let mut command = home.command(&["--remove"]);
    command.env("AGY_DOES_NOTHING", "1");
    let expected =
        "bark: bark is still in Antigravity, though `agy mcp remove bark` did not fail\n";
    assert_eq!(failed(&run(&mut command)), expected);
    assert_eq!(home.read("hooks.json"), Some(home.hooks()));
}

#[test]
fn it_needs_a_home_with_a_full_path() {
    let home = Home::new();
    for place in ["", "relative", "./x"] {
        for args in [&[][..], &["--write"], &["--remove"]] {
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

#[test]
fn it_says_which_version_it_is() {
    let home = Home::new();
    let mut command = home.program(&home.path("bin/bark-agy"));
    let version = said(&run(command.arg("--version")));
    assert!(
        version.starts_with(&format!("bark-agy {}", env!("CARGO_PKG_VERSION"))),
        "{version}"
    );
}
