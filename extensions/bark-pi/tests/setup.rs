//! `bark-pi setup`, against a home and a `pi` of its own. Never against the real ones.

use std::ffi::OsStr;
use std::fs;
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _, symlink};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use bark_testkit::process::{copy_program, make_pipe, run, write_program};
use tempfile::TempDir;

const PROGRAM: &str = env!("CARGO_BIN_EXE_bark-pi");
/// The text that it writes, but for the path of bark.
const SCRIPT: &str = include_str!("../src/bark.js");
/// What an older bark wrote.
const OLDER: [&str; 2] = [
    include_str!("../src/bark-1.js"),
    include_str!("../src/bark-2.js"),
];

/// `pi mcp remove`, as pi 1.11.0 does it: it takes the entry out of `mcp.json` in pi's folder, keeps the rest in its
/// order, and writes through a link. It refuses a file that is not JSON, and an entry that is not there. It notes
/// from where and with what it was called.
///
/// It reads only a file as pi itself writes it, and says so about any other.
const PI: &str = r#"#!/bin/sh
printf '%s|%s\n' "$PWD" "$*" >> "$HOME/calls"
place=${PI_CODING_AGENT_DIR:-$HOME/.pi/agent}
case "$place" in '~') place=$HOME ;; '~/'*) place=$HOME/${place#'~/'} ;; esac
file=$place/mcp.json
[ "$*" = "mcp remove bark" ] || { echo "stand-in: only \`mcp remove bark\`" >&2; exit 3; }
# What a test has happen before pi does its work.
[ -z "$PI_FIRST" ] || eval "$PI_FIRST"
[ -z "$PI_FAILS" ] || { printf 'Could not update %s: %b\n' "$file" "$PI_FAILS" >&2; exit 1; }
[ -n "$PI_DOES_NOTHING" ] || {
    grep -q '^    "bark": {$' "$file" || { echo "No global MCP server named \"bark\" in $file." >&2; exit 1; }
    awk '
        state == 0 && /^  "mcpServers": \{$/ { state = 1; next }
        state == 0 { head = head $0 "\n"; next }
        state == 1 && !inside && /^  \},?$/ { comma = ($0 ~ /,$/) ? "," : ""; state = 2; next }
        state == 1 && !inside && /^    "[^"]*": \{$/ { inside = 1; names[++n] = $1; block[n] = $0; next }
        state == 1 && inside {
            line = $0
            if ($0 ~ /^    \},?$/) { inside = 0; sub(/,$/, "", line) }
            block[n] = block[n] "\n" line; next
        }
        state == 1 { odd = 1 }
        state == 2 { tail = tail $0 "\n" }
        END {
            if (state != 2 || odd) exit 3
            for (i = 1; i <= n; i++) if (names[i] != "\"bark\":") all = all (all ? ",\n" : "") block[i]
            printf "%s", head
            print all ? "  \"mcpServers\": {\n" all "\n  }" comma : "  \"mcpServers\": {}" comma
            printf "%s", tail
        }' "$file" > "$HOME/new" || { echo "stand-in: only a file as pi writes it" >&2; exit 3; }
    cat "$HOME/new" > "$file"
    rm "$HOME/new"
}
[ -z "$PI_ENDS_BADLY" ] || { echo "late" >&2; exit 1; }
echo "Removed global MCP server \"bark\" from $file."
"#;

const CALL: &str = "/|mcp remove bark\n";

const NOW: &str = "bark is in pi now. A window that is open now gets it with `/reload`.\n";
const ALREADY: &str = "bark is already in pi.\n";
const NOT: &str = "bark is not in pi.\n";
const GONE: &str = "bark is no longer in pi. A window that is open now keeps it until `/reload`, `/new` or its end.\n";

/// What it says after waking was turned on for a bark that is in pi already.
const LATER: &str =
    "A window that is open now is woken once its next turn has ended, or after `/reload`.\n";

/// What the plan says when an entry would go.
const PROJECTS: &str = "\nA project whose `.pi/mcp.json` turns `bark` off with `enabled` alone needs that server: \
    without it, bark runs there too.\n";

const OLD: &str = "/old/place/bark";

/// An entry of `mcp.json` as pi writes it, with these lines more.
fn entry(name: &str, command: &str, more: &str) -> String {
    format!(
        "    \"{name}\": {{\n      \"command\": \"{command}\",\n      \"args\": [\n        \"mcp\"\n      ]{more}\n    }}"
    )
}

/// The whole file, as pi writes it, with something else of the user in it.
fn servers(entries: &[String]) -> String {
    let servers = match entries {
        [] => "{}".to_owned(),
        _ => format!("{{\n{}\n  }}", entries.join(",\n")),
    };
    format!("{{\n  \"mcpServers\": {servers},\n  \"autoEnableCodemode\": false\n}}\n")
}

fn zeta() -> String {
    entry("zeta", "/bin/z", ",\n      \"foo\": \"bar\"")
}

/// The file for a bark with a plain path.
fn script(bark: &str) -> String {
    SCRIPT.replace("/the/path/of/bark", bark)
}

struct Home {
    root: TempDir,
}

impl Home {
    /// With a `pi`, a bark, and this program next to that bark.
    fn new() -> Self {
        // Without a link in it, as the program names it: on a Mac the folder for temporary files is one.
        let place = std::env::temp_dir().canonicalize().unwrap();
        let home = Self {
            root: tempfile::tempdir_in(place).unwrap(),
        };
        for folder in ["bin", "other", ".pi/agent"] {
            fs::create_dir_all(home.path(folder)).unwrap();
        }
        write_program(&home.path("bin/pi"), PI);
        write_program(&home.path("bin/bark"), "#!/bin/sh\n");
        copy_program(Path::new(PROGRAM), &home.path("bin/bark-pi"));
        home
    }

    fn without_pi(self) -> Self {
        fs::remove_file(self.path("bin/pi")).unwrap();
        self
    }

    fn path(&self, name: &str) -> PathBuf {
        self.root.path().join(name)
    }

    /// The bark that lies next to the program.
    fn bark(&self) -> String {
        let bark = self.path("bin/bark");
        bark.into_os_string().into_string().unwrap()
    }

    fn servers(&self) -> PathBuf {
        self.path(".pi/agent/mcp.json")
    }

    fn file(&self) -> PathBuf {
        self.path(".pi/agent/extensions/bark.js")
    }

    /// What the file of the servers holds.
    fn serves(&self, text: &str) {
        fs::write(self.servers(), text).unwrap();
    }

    /// What the file of bark holds.
    fn write(&self, text: &str) {
        fs::create_dir_all(self.path(".pi/agent/extensions")).unwrap();
        fs::write(self.file(), text).unwrap();
    }

    fn own(&self) -> String {
        script(&self.bark())
    }

    /// Bark's file as it is now.
    fn written(&self) -> Option<String> {
        fs::read_to_string(self.file()).ok()
    }

    fn served(&self) -> Option<String> {
        fs::read_to_string(self.servers()).ok()
    }

    /// From where and with what `pi` was called.
    fn calls(&self) -> String {
        fs::read_to_string(self.path("calls")).unwrap_or_default()
    }

    /// A program that finds this home and this `pi`, and nothing of the real ones.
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
        let mut command = self.program(&self.path("bin/bark-pi"));
        command.arg("setup").args(args);
        command
    }

    #[track_caller]
    fn works(&self, args: &[&str]) -> String {
        said(&run(&mut self.command(args)))
    }

    #[track_caller]
    fn fails(&self, args: &[&str]) -> String {
        failed(&run(&mut self.command(args)))
    }

    /// The plan that it shows without an option, which changes nothing and does not call `pi`. It ends with what a yes
    /// costs, which is not in here.
    #[track_caller]
    fn shows(&self) -> String {
        let before = self.all();
        let shown = self.works(&[]);
        assert_eq!(self.all(), before);
        let will = format!("\n{}", self.will_wake());
        let plan = shown.strip_suffix(&will);
        plan.unwrap_or_else(|| panic!("{shown}")).to_owned()
    }

    /// Whether bark wakes a window, in a file beside those of pi.
    fn switch(&self) -> PathBuf {
        self.path(".pi/agent/bark.toml")
    }

    /// What that file says, without the lines for its reader.
    fn turned(&self) -> Option<String> {
        let text = fs::read_to_string(self.switch()).ok()?;
        let says: Vec<_> = text.lines().filter(|it| !it.starts_with('#')).collect();
        Some(says.join("\n"))
    }

    fn will_wake(&self) -> String {
        format!(
            "bark will then wake an idle window of pi when mail comes for it. Each time is a turn on your account. \
            `bark-pi setup --write --no-wake` turns that off, now or later, in {}.\n",
            self.switch().display()
        )
    }

    fn wakes(&self) -> String {
        format!(
            "bark wakes an idle window of pi when mail comes for it. Each time is a turn on your account. `bark-pi \
            setup --write --no-wake` turns that off, in {}.\n",
            self.switch().display()
        )
    }

    fn sleeps(&self) -> String {
        format!(
            "bark does not wake a window of pi: it hears of its mail at your next prompt. `bark-pi setup --write \
            --wake` turns that on, in {}.\n",
            self.switch().display()
        )
    }

    /// What `--write` says, with this about the rest.
    fn now(&self, rest: &str) -> String {
        format!("{NOW}{rest}{}", self.wakes())
    }

    /// Where bark is in and wakes.
    fn already(&self) -> String {
        format!("{ALREADY}{}", self.wakes())
    }

    /// What `--remove` says where bark was in and woke, with this about the rest.
    fn gone(&self, rest: &str) -> String {
        format!("{GONE}{}{rest}", self.is_off())
    }

    fn is_off(&self) -> String {
        format!("Waking is off: {} is deleted.\n", self.switch().display())
    }

    fn says_yes(&self) {
        fs::write(self.switch(), "wake = true\n").unwrap();
    }

    /// It ends with this number, says this, and changes nothing.
    #[track_caller]
    fn ends(&self, args: &[&str], code: i32, says: &str) {
        let before = self.all();
        let ran = run(&mut self.command(args));
        assert!(
            ran.status.code() == Some(code) && ran.stderr.is_empty(),
            "{ran:?}"
        );
        assert_eq!(String::from_utf8(ran.stdout).unwrap(), says, "{args:?}");
        assert_eq!(self.all(), before, "{args:?}");
    }

    /// Neither shown nor written: it says why, and nothing changed.
    #[track_caller]
    fn refuses(&self, why: &str) {
        for args in [&[][..], &["--write"]] {
            let before = self.all();
            assert_eq!(self.fails(args), format!("bark: {why}\n"), "{args:?}");
            assert_eq!(self.all(), before, "{args:?}");
        }
    }

    /// Everything in the home but the programs, to see that nothing changed.
    fn all(&self) -> Vec<(PathBuf, Vec<u8>)> {
        let mut found = Vec::new();
        let mut folders = vec![self.root.path().to_path_buf()];
        while let Some(folder) = folders.pop() {
            for file in fs::read_dir(&folder).unwrap() {
                let file = file.unwrap().path();
                let kind = fs::symlink_metadata(&file).unwrap().file_type();
                let holds = match () {
                    () if kind.is_dir() && !file.ends_with("bin") => {
                        folders.push(file.clone());
                        Vec::new()
                    }
                    () if kind.is_symlink() => {
                        let to = fs::read_link(&file).unwrap();
                        to.as_os_str().as_bytes().to_vec()
                    }
                    () if kind.is_file() => fs::read(&file).unwrap(),
                    () => Vec::new(),
                };
                found.push((file, holds));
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

fn is_root(home: &Home) -> bool {
    fs::metadata(home.path("bin")).unwrap().uid() == 0
}

#[test]
fn without_an_option_it_shows_the_whole_file_and_changes_nothing() {
    let home = Home::new();
    let expected = format!(
        "bark needs a file in pi. Nothing has changed yet.\n\n\
        The file, {}:\n\n{}\n\
        pi loads it by itself, and it gives each session bark's server.\n",
        home.file().display(),
        home.own()
    );
    assert_eq!(home.shows(), expected);
    assert_eq!(home.calls(), "");
}

#[test]
fn it_writes_the_file_and_takes_it_out_again() {
    let home = Home::new();
    assert_eq!(home.works(&["--write"]), home.now(""));
    assert_eq!(home.written(), Some(home.own()));
    let mode = fs::metadata(home.file()).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
    assert_eq!(home.turned().unwrap(), "wake = true");
    // Nothing lies beside it: pi would load a second file as well.
    let beside = fs::read_dir(home.path(".pi/agent/extensions")).unwrap();
    assert_eq!(beside.count(), 1);

    home.ends(&[], 3, &home.already());
    home.ends(&["--write"], 0, &home.already());
    assert_eq!(home.works(&["--remove"]), home.gone(""));
    assert_eq!(home.written(), None);
    assert_eq!(home.turned(), None);
    home.ends(&["--remove"], 0, NOT);
    // Without an entry there is nothing to ask pi for.
    assert_eq!((home.calls(), home.served()), (String::new(), None));
}

/// A bark that did not know its own older file would take it for somebody else's, and leave it there for good.
#[test]
fn an_older_text_of_bark_is_replaced_or_taken_out() {
    for older in OLDER {
        let of = |bark: &str| older.replace("/the/path/of/bark", bark);
        let home = Home::new();
        assert_ne!(of(&home.bark()), home.own());
        fs::create_dir_all(home.path(".pi/agent/extensions")).unwrap();
        let writes = || fs::write(home.file(), of(&home.bark())).unwrap();
        writes();
        let shown = home.shows();
        assert!(shown.contains("has an older text"), "{shown}");
        assert_eq!(home.written(), Some(of(&home.bark())));
        let said = home.works(&["--write"]);
        assert!(said.contains("had an older text"), "{said}");
        assert_eq!(home.written(), Some(home.own()));

        writes();
        assert_eq!(home.works(&["--remove"]), home.gone(""));
        assert_eq!(home.written(), None);
    }
}

/// Also where pi has not started yet and made nothing.
#[test]
fn it_makes_the_folders_that_are_missing() {
    let home = Home::new();
    fs::remove_dir_all(home.path(".pi")).unwrap();
    assert_eq!(home.works(&["--write"]), home.now(""));
    assert_eq!(home.written(), Some(home.own()));
}

/// The page told people to write this entry themselves. It comes before the file, and with it bark does not hear
/// which session it is for.
#[test]
fn an_entry_of_this_bark_goes_when_the_file_is_there() {
    for exposure in [
        "",
        ",\n      \"exposure\": \"direct\"",
        ",\n      \"type\": \"stdio\"",
    ] {
        let home = Home::new();
        let own = entry("bark", &home.bark(), exposure);
        home.serves(&servers(&[own.clone(), zeta()]));
        let shown = home.shows();
        let goes = format!(
            "\nThe server `bark` in {} would go: with it, bark does not hear which session it is for. pi takes it \
            out:\n\npi mcp remove bark\n{PROJECTS}",
            home.servers().display()
        );
        assert!(shown.starts_with("bark needs a file in pi. "), "{shown}");
        assert!(shown.ends_with(&goes), "{shown}");

        // The file comes first: until pi has taken the entry out, a session that starts has bark by the entry.
        let mut write = home.command(&["--write"]);
        write.env(
            "PI_FIRST",
            "cp \"$HOME/.pi/agent/extensions/bark.js\" \"$HOME/was\"",
        );
        let gone = format!(
            "The server `bark` is gone from {}: the file does its work.\n",
            home.servers().display()
        );
        assert_eq!(said(&run(&mut write)), home.now(&gone));
        assert_eq!(fs::read_to_string(home.path("was")).unwrap(), home.own());
        assert_eq!(home.written(), Some(home.own()));
        assert_eq!(home.served(), Some(servers(&[zeta()])));
        assert_eq!(home.calls(), CALL);
        home.ends(&[], 3, &home.already());

        // Somebody wrote it again.
        home.serves(&servers(&[own]));
        let shown = home.shows();
        let there = format!(
            "bark needs a change in pi. Nothing has changed yet.\n\nThe file is there already, {}.\n{goes}",
            home.file().display()
        );
        assert_eq!(shown, there);
        assert_eq!(home.works(&["--write"]), home.now(&gone));
        assert_eq!(home.served(), Some(servers(&[])));
    }
}

/// From an install in another place, or written by hand. It is a bark's all the same, and goes as this one's does.
#[test]
fn an_entry_of_another_bark_goes_too_and_is_named() {
    for (command, now, was) in [
        (OLD, "starts another bark", "started another bark"),
        (
            "bark",
            "starts a bark without a full path",
            "started a bark without a full path",
        ),
    ] {
        let home = Home::new();
        home.serves(&servers(&[entry("bark", command, ""), zeta()]));
        let named = home.servers().display().to_string();
        let goes = format!(
            "\nThe server `bark` in {named} {now}, and would go: with it, bark does not hear which session it is for. \
            pi takes it out:\n\npi mcp remove bark\n{PROJECTS}"
        );
        let shown = home.shows();
        assert!(shown.ends_with(&goes), "{shown}");
        let gone = format!(
            "The server `bark`, which {was}, is gone from {named}: the file does its work.\n"
        );
        assert_eq!(home.works(&["--write"]), home.now(&gone));
        assert_eq!(home.written(), Some(home.own()));
        assert_eq!(home.served(), Some(servers(&[zeta()])));
        assert_eq!(home.calls(), CALL);
        home.ends(&[], 3, &home.already());
    }
}

/// It goes by the file and not by what pi says about its work. A session has bark in each of these cases, and what
/// is still to do is said.
#[test]
fn when_pi_does_not_take_the_entry_out_it_says_what_is_there() {
    let start = || {
        let home = Home::new();
        home.serves(&servers(&[entry("bark", &home.bark(), "")]));
        home
    };
    let still = |home: &Home, lead: &str| {
        format!(
            "bark: {lead}The file is in, and the server `bark` is still in {}. It comes before the file, so bark does \
            not hear which session it is for: take the server out by hand, or run `bark setup pi --write` again\n",
            home.servers().display()
        )
    };
    let write = |home: &Home, name: &str, value: &str| {
        let mut command = home.command(&["--write"]);
        run(command.env(name, value))
    };
    let home = start();
    let lead = format!(
        "`pi mcp remove bark` failed. pi said:\n    Could not update {}: no \\u{{1b}}[31mway\n",
        home.servers().display()
    );
    let ran = write(&home, "PI_FAILS", r"no \033[31mway");
    assert_eq!(failed(&ran), still(&home, &lead));
    assert_eq!(home.written(), Some(home.own()));

    let home = start();
    let ran = write(&home, "PI_DOES_NOTHING", "1");
    let lead = "`pi mcp remove bark` reported no error. ";
    assert_eq!(failed(&ran), still(&home, lead));

    // It did it, and what went wrong afterwards is not about this.
    let home = start();
    let ran = write(&home, "PI_ENDS_BADLY", "1");
    assert!(said(&ran).starts_with(NOW), "{ran:?}");
    assert_eq!(home.served(), Some(servers(&[])));

    let home = start();
    let ran = write(&home, "PI_FIRST", "echo zebra > \"$file\"");
    let why = failed(&ran);
    let cannot = format!(
        "The file is in. {} is not the JSON that pi keeps there, at line 1, so bark cannot tell whether the server \
        `bark` is still in it\n",
        home.servers().display()
    );
    assert!(why.ends_with(&cannot) && !why.contains("zebra"), "{why}");
}

/// bark says that it is in only after it has looked once more: pi had the time to do something else.
#[test]
fn a_file_that_is_gone_when_pi_is_done_is_not_in() {
    for (first, what) in [
        ("rm \"$place/extensions/bark.js\"", "is not there any more"),
        (
            "echo zebra > \"$place/extensions/bark.js\"",
            "is not as bark wrote it any more",
        ),
        (
            "echo > \"$place/extensions/index.ts\"",
            "is in, but pi does not load it",
        ),
    ] {
        let home = Home::new();
        home.serves(&servers(&[entry("bark", &home.bark(), "")]));
        let ran = run(home.command(&["--write"]).env("PI_FIRST", first));
        let why = format!(
            "bark: {} {what}, and the server `bark` is gone from {}. So bark is not in pi: run `bark setup pi \
            --write` again\n",
            home.file().display(),
            home.servers().display()
        );
        assert_eq!(failed(&ran), why);
    }
}

/// What it writes first lies beside the file for a moment, and pi may start just then: pi loads what ends in `.js`
/// or `.ts`. And a write that fails leaves nothing there.
#[test]
fn what_it_writes_first_is_nothing_that_pi_loads_and_does_not_stay() {
    let limited = |home: &Home, trap: &str| {
        let mut command = home.program(Path::new("/bin/sh"));
        let script = format!("{trap} ulimit -f 0; exec \"$0\" setup --write");
        command.args(["-c", &script]).arg(home.path("bin/bark-pi"));
        run(&mut command)
    };
    let lies = |home: &Home| -> Vec<String> {
        let files = fs::read_dir(home.path(".pi/agent/extensions")).unwrap();
        let name = |file: fs::DirEntry| file.file_name().into_string().unwrap();
        files.map(|file| name(file.unwrap())).collect()
    };
    // The system ends it in the middle of its work.
    let home = Home::new();
    let ran = limited(&home, "");
    assert_eq!(ran.status.code(), None, "{ran:?}");
    let left = lies(&home);
    assert_eq!(left.len(), 1, "{left:?}");
    assert!(
        !left[0].ends_with(".js") && !left[0].ends_with(".ts"),
        "{left:?}"
    );
    // Or tells it that it cannot write.
    let home = Home::new();
    let why = failed(&limited(&home, "trap '' XFSZ;"));
    assert!(why.starts_with("bark: cannot write "), "{why}");
    assert!(why.ends_with(", so nothing changed\n"), "{why}");
    assert_eq!(lies(&home), [""; 0]);
}

/// pi passes over the file: then an entry that works must stay, and nobody is told that bark is in.
#[test]
fn where_pi_does_not_load_the_file_nothing_changes() {
    type Case<'a> = (&'a str, &'a str, &'a str, &'a str);
    let hides = "leaves bark's file out";
    let may = "has a line that may leave bark's file out";
    let list = "add the line `!bark.js` at its end";
    let index = "is in the way: pi loads only that one from its folder";
    let own = "move it into a folder of its own in there";
    let package = "names what pi loads from that folder, and bark's file is not among it";
    let odd = "is not the JSON that pi reads there, and bark cannot tell whether pi loads its file";
    let set = "has a pattern in `extensions` that may leave bark's file out";
    let plus =
        "add `+extensions/bark.js` to that list, or take the pattern out if it starts with `-`";
    let right = "put that right";
    let cases: [Case; 25] = [
        ("extensions/index.ts", "", index, own),
        ("extensions/index.js", "", index, own),
        (
            "extensions/package.json",
            r#"{"pi": {"extensions": ["./mine.ts"]}}"#,
            package,
            "add `./bark.js` to its `pi.extensions`",
        ),
        (
            "extensions/package.json",
            r#"{"pi": {"extensions": 7}}"#,
            odd,
            right,
        ),
        ("extensions/package.json", "zebra", odd, right),
        ("extensions/.gitignore", "bark.js", hides, list),
        ("extensions/.gitignore", "!bark.js\n/BARK.js\n", hides, list),
        ("extensions/.ignore", "*\n!mine.ts\n", hides, list),
        ("extensions/.ignore", "# all\r\n*.js\r\n", hides, list),
        ("extensions/.fdignore", "[a-c]ark.js", may, list),
        ("extensions/.fdignore", "**/b*", may, list),
        ("extensions/.gitignore", " !bark.js\n", may, list),
        ("extensions/.gitignore", "*\n!*.js\n", may, list),
        ("settings.json", "zebra", odd, right),
        // Without a sign it is a filter, on the files that the other entries name.
        (
            "settings.json",
            r#"{"extensions": ["~/.pi/agent/extensions", "*.ts"]}"#,
            set,
            plus,
        ),
        (
            "settings.json",
            r#"{"extensions": ["*.ts", "~/.pi/agent/extensions"]}"#,
            set,
            plus,
        ),
        (
            "settings.json",
            r#"{"extensions": ["extensions", "mine.?s"]}"#,
            set,
            plus,
        ),
        (
            "settings.json",
            r#"{"extensions": ["*.ts", "+bark.js"]}"#,
            set,
            plus,
        ),
        ("settings.json", r#"{"extensions": 7}"#, odd, right),
        ("settings.json", r#"{"extensions": ["a", 7]}"#, odd, right),
        (
            "settings.json",
            r#"{"extensions": ["!extensions/*"]}"#,
            set,
            plus,
        ),
        (
            "settings.json",
            r#"{"extensions": ["!./extensions/bark.js"]}"#,
            set,
            plus,
        ),
        (
            "settings.json",
            r#"{"extensions": ["-file:///x/bark.js"]}"#,
            set,
            plus,
        ),
        (
            "settings.json",
            r#"{"extensions": ["-/x//bark.js"]}"#,
            set,
            plus,
        ),
        (
            "settings.json",
            r#"{"extensions": ["!**/{a,b}ark.js", "+bark.js"]}"#,
            set,
            plus,
        ),
    ];
    for (file, text, what, then) in cases {
        for has_entry in [true, false] {
            for has_file in [true, false] {
                let home = Home::new();
                let path = home.path(".pi/agent").join(file);
                fs::create_dir_all(path.parent().unwrap()).unwrap();
                fs::write(&path, text).unwrap();
                if has_entry {
                    home.serves(&servers(&[entry("bark", &home.bark(), "")]));
                }
                if has_file {
                    home.write(&home.own());
                }
                home.refuses(&format!(
                    "{} {what}, so nothing changed: {then}, and then run this again",
                    path.display()
                ));
            }
        }
    }
}

/// These lie there too, and pi loads the file all the same.
#[test]
fn what_does_not_keep_pi_from_the_file_is_no_reason_to_stop() {
    for (file, text) in [
        ("extensions/mine.ts", ""),
        ("extensions/mine/index.ts", ""),
        ("extensions/package.json", r#"{"type": "module"}"#),
        ("extensions/package.json", r#"{"pi": {"extensions": []}}"#),
        (
            "extensions/package.json",
            r#"{"pi": {"extensions": ["./mine.ts", "./bark.js"]}}"#,
        ),
        (
            "extensions/.gitignore",
            "\n# bark.js\nnode_modules/\n*.log\n.env\nold/bark.js\nbark.js/\n",
        ),
        ("extensions/.gitignore", "*\n!bark.js\n"),
        ("extensions/.ignore", "[a-c]*\r\n!/bark.js\r\n*.ts"),
        ("settings.json", ""),
        ("settings.json", "\u{feff}{\"extensions\": null}"),
        (
            "settings.json",
            r#"{"extensions": ["/x/mine.ts", "-builtin:mcp-x", "!old.ts", "-bark.js"]}"#,
        ),
        (
            "settings.json",
            r#"{"extensions": ["*.ts", "extensions", "+extensions/bark.js"]}"#,
        ),
        (
            "settings.json",
            r#"{"extensions": ["extensions", "/x/mine", "+*.ts"]}"#,
        ),
        (
            "settings.json",
            r#"{"extensions": ["!**", "+extensions/bark.js"]}"#,
        ),
    ] {
        let home = Home::new();
        let path = home.path(".pi/agent").join(file);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, text).unwrap();
        home.serves(&servers(&[entry("bark", &home.bark(), "")]));
        let ran = home.works(&["--write"]);
        assert!(ran.starts_with(NOW), "{file} {text}: {ran}");
        home.ends(&[], 3, &home.already());
    }
    // With a list of its own in `package.json`, pi looks for nothing else.
    let home = Home::new();
    let folder = home.path(".pi/agent/extensions");
    fs::create_dir(&folder).unwrap();
    let names = r#"{"pi": {"extensions": ["bark.js"]}}"#;
    fs::write(folder.join("package.json"), names).unwrap();
    fs::write(folder.join("index.ts"), "").unwrap();
    fs::write(folder.join(".gitignore"), "*").unwrap();
    assert_eq!(home.works(&["--write"]), home.now(""));
}

/// `pi config` writes that. It is its user's word, as `enabled` is for a server.
#[test]
fn a_file_that_somebody_turned_off_stays_off() {
    let full = |home: &Home| home.file().display().to_string();
    let patterns: [&dyn Fn(&Home) -> String; 7] = [
        &|_| "-extensions/bark.js".into(),
        &|_| "-./extensions/bark.js".into(),
        &|_| "-~/.pi/agent/extensions/bark.js".into(),
        &|home| format!("-{}", full(home)),
        &|_| "!extensions/bark.js".into(),
        &|_| "!bark.js".into(),
        &|home| format!("!{}", full(home)),
    ];
    for pattern in patterns {
        for has_entry in [true, false] {
            for has_file in [true, false] {
                let home = Home::new();
                let settings = home.path(".pi/agent/settings.json");
                let pattern = pattern(&home);
                // The one with a minus is stronger than this, and the other one is not there with it.
                let more = if pattern.starts_with('-') {
                    "+extensions/bark.js"
                } else {
                    "-mine.ts"
                };
                let text = format!(r#"{{"extensions": ["{more}", "{pattern}"]}}"#);
                fs::write(&settings, text).unwrap();
                if has_entry {
                    home.serves(&servers(&[entry("bark", &home.bark(), "")]));
                }
                if has_file {
                    home.write(&home.own());
                }
                let says = format!(
                    "bark's file is turned off in pi: `extensions` in {} leaves {} out. To turn it on, take that entry out there.\n{}",
                    settings.display(),
                    home.file().display(),
                    home.sleeps()
                );
                home.ends(&[], 3, &says);
                home.ends(&["--write"], 0, &says);
            }
        }
    }
}

/// Somebody set more in it: only `--remove` takes that out.
#[test]
fn an_entry_that_the_file_does_not_stand_for_stops_it() {
    let env = ",\n      \"env\": {\n        \"TOKEN\": \"zebra\"\n      }";
    let odd = ",\n      \"exposure\": \"codemode\"";
    for (command, more, what) in [
        (None, env, "has `env`, which bark's file would not keep"),
        (
            None,
            odd,
            "has `exposure`, which bark's file would not keep",
        ),
        (
            None,
            ",\n      \"\\u001b[31m\": 1",
            "has a key that is no plain word, which bark's file would not keep",
        ),
        (
            Some(OLD),
            env,
            "has `env`, which bark's file would not keep",
        ),
        (
            None,
            ",\n      \"type\": \"sse\"",
            "has `type`, which bark's file would not keep",
        ),
        (
            None,
            ",\n      \"enabled\": \"no\"",
            "has `enabled`, which bark's file would not keep",
        ),
    ] {
        let home = Home::new();
        let command = command.map_or_else(|| home.bark(), str::to_owned);
        home.serves(&servers(&[entry("bark", &command, more), zeta()]));
        home.refuses(&format!(
            "the server `bark` in {} {what}, so nothing changed: `bark setup pi --remove` takes it out, and then \
            run this again",
            home.servers().display()
        ));
        let had = match what.split('`').nth(1) {
            Some(key) => format!("The server had `{key}`, which bark does not write.\n"),
            None if what.contains("plain") => {
                "The server had a key that is no plain word, which bark does not write.\n".into()
            }
            None => unreachable!("{what}"),
        };
        assert_eq!(home.works(&["--remove"]), format!("{GONE}{had}"));
        assert_eq!(home.served(), Some(servers(&[zeta()])));
    }
}

#[test]
fn an_entry_that_somebody_turned_off_stays_off() {
    let off = ",\n      \"enabled\": false";
    for has_file in [false, true] {
        let home = Home::new();
        home.serves(&servers(&[entry("bark", &home.bark(), off)]));
        if has_file {
            home.write(&home.own());
        }
        let says = format!(
            "bark is turned off in pi: `enabled` is false for the server `bark` in {}. `bark setup pi --remove` takes \
            that server out.\n{}",
            home.servers().display(),
            home.sleeps()
        );
        home.ends(&[], 3, &says);
        home.ends(&["--write"], 0, &says);
        home.works(&["--remove"]);
        assert_eq!((home.served(), home.written()), (Some(servers(&[])), None));
    }
    // Whichever bark it is, and whatever else it has.
    for (command, more) in [(OLD, ""), ("bark", ""), (OLD, ",\n      \"cwd\": \"/x\"")] {
        let home = Home::new();
        home.serves(&servers(&[entry("bark", command, &format!("{off}{more}"))]));
        let ran = run(&mut home.command(&[]));
        assert_eq!(ran.status.code(), Some(3), "{command}{more}: {ran:?}");
        home.works(&["--write"]);
        assert_eq!((home.written(), home.calls()), (None, String::new()));
    }
    // One that says that it is on is as one that does not say it.
    let home = Home::new();
    let on = ",\n      \"enabled\": true";
    home.serves(&servers(&[entry("bark", &home.bark(), on)]));
    assert!(home.works(&["--write"]).starts_with(NOW));
}

#[test]
fn a_server_of_somebody_else_stays_and_stops_it() {
    let stdio = |command: &str, args: &str| {
        format!("{{\"mcpServers\": {{\"bark\": {{\"command\": {command}, \"args\": {args}}}}}}}")
    };
    for (text, why) in [
        (
            stdio("\"/bin/other\"", "[\"mcp\"]"),
            "its `command` is another program",
        ),
        (
            stdio("\"/x/bark\"", "[\"mcp\", \"-v\"]"),
            "its `args` are not `mcp` alone",
        ),
        (
            stdio("\"/x/bark\"", "\"mcp\""),
            "its `args` are not `mcp` alone",
        ),
        (stdio("7", "[\"mcp\"]"), "it has no `command`"),
        (
            r#"{"mcpServers": {"bark": {"url": "https://zebra.example"}}}"#.into(),
            "it has no `command`",
        ),
        (
            r#"{"mcpServers": {"bark": {"enabled": false}}}"#.into(),
            "it has no `command`",
        ),
        (
            r#"{"mcpServers": {"bark": 7}}"#.into(),
            "it is not an object",
        ),
    ] {
        let home = Home::new();
        home.serves(&text);
        let what = format!(
            "server `bark` in {} is not bark's ({why})",
            home.servers().display()
        );
        home.refuses(&format!(
            "the {what}, so nothing changed: give it another name there or take it out by hand, and then run this \
            again"
        ));
        let stays = format!("The {what} and stays: take it out by hand if it shall go.\n");
        home.ends(&["--remove"], 0, &format!("{NOT}{stays}"));
        // bark's own file goes all the same.
        home.write(&home.own());
        assert_eq!(home.works(&["--remove"]), format!("{GONE}{stays}"));
        assert_eq!((home.written(), home.served()), (None, Some(text)));
        assert_eq!(home.calls(), "");
    }
}

/// Without knowing what is in it, bark cannot say that its file is what pi goes by. What is bark's alone goes all
/// the same.
#[test]
fn a_file_of_the_servers_that_it_cannot_read_stops_it() {
    type Makes = fn(&Path);
    let cases: [(Makes, &str); 8] = [
        (
            |file| fs::write(file, "{\n  // zebra\n}").unwrap(),
            "is not the JSON that pi keeps there, at line 2",
        ),
        (
            |file| fs::write(file, "").unwrap(),
            "is not the JSON that pi keeps there, at line 1",
        ),
        (
            |file| fs::write(file, "[]").unwrap(),
            "is not the JSON that pi keeps there, at line 1",
        ),
        (
            |file| fs::write(file, r#"{"mcpServers": []}"#).unwrap(),
            "has an `mcpServers` that is not an object",
        ),
        (|file| fs::create_dir(file).unwrap(), "is not a file"),
        (|file| make_pipe(file), "is not a file"),
        (
            |file| symlink("nowhere", file).unwrap(),
            "is a link to nothing",
        ),
        (
            |file| {
                let long = fs::File::create(file).unwrap();
                long.set_len(64 * 1024 * 1024 + 1).unwrap();
            },
            "is too long for a file of pi",
        ),
    ];
    for (makes, why) in cases {
        let home = Home::new();
        makes(&home.servers());
        let why = format!("{} {why}", home.servers().display());
        for args in [&[][..], &["--write"]] {
            assert_eq!(
                home.fails(args),
                format!("bark: {why}, so nothing changed\n")
            );
        }
        let cannot = format!("bark: {why}, so bark cannot tell whether its server is in it");
        assert_eq!(
            home.fails(&["--remove"]),
            format!("{cannot}. Nothing changed\n")
        );
        home.write(&home.own());
        assert_eq!(
            home.fails(&["--remove"]),
            format!("{cannot}. The file is out\n")
        );
        assert_eq!((home.written(), home.calls()), (None, String::new()));
    }
}

/// pi reads a file that starts with this mark, and one without servers.
#[test]
fn what_pi_reads_it_reads_too() {
    for text in [
        "\u{feff}{\"mcpServers\": {}}",
        "{}",
        " {\"autoEnableCodemode\": true}\n",
    ] {
        let home = Home::new();
        home.serves(text);
        assert_eq!(home.works(&["--write"]), home.now(""));
        assert_eq!(home.served().as_deref(), Some(text));
    }
}

#[test]
fn a_file_that_bark_did_not_write_stays_and_stops_it() {
    let own = script("/x/bark");
    for text in [
        String::new(),
        "export default function () {}\n".into(),
        // bark's own, changed by one sign, or for something that is no bark.
        own.replace("direct", "Direct"),
        format!("{own}\n"),
        format!("\u{feff}{own}"),
        own.replace("/x/bark", "/x/other"),
        own.replace("/x/bark", "x/bark"),
        // The same path, but not as bark writes it. Code behind it.
        own.replace("/x/bark", "\\/x/bark"),
        own.replace("\"/x/bark\"", "\"/x/bark\" + zebra() + \"/bark\""),
        own.repeat(100),
        "\u{1b}[31m".into(),
    ] {
        let home = Home::new();
        home.write(&text);
        home.refuses(&format!(
            "{} is not as bark writes it, so nothing changed: move it out of that folder, and then run this again",
            home.file().display()
        ));
        let stays = format!(
            "{} is not as bark writes it and stays: take it out by hand if it shall go.\n",
            home.file().display()
        );
        home.ends(&["--remove"], 0, &format!("{NOT}{stays}"));
        // An entry of bark goes all the same.
        home.serves(&servers(&[entry("bark", OLD, "")]));
        assert_eq!(home.works(&["--remove"]), format!("{GONE}{stays}"));
        assert_eq!(home.written(), Some(text));
    }
}

#[test]
fn what_lies_there_and_is_no_file_stays_and_stops_it() {
    type Makes = fn(&Path);
    let cases: [Makes; 3] = [
        |file| fs::create_dir(file).unwrap(),
        |file| make_pipe(file),
        |file| symlink("nowhere", file).unwrap(),
    ];
    for makes in cases {
        let home = Home::new();
        fs::create_dir(home.path(".pi/agent/extensions")).unwrap();
        makes(&home.file());
        let named = home.file().display().to_string();
        home.refuses(&format!(
            "{named} is not as bark writes it, so nothing changed: move it out of that folder, and then \
            run this again"
        ));
        let stays = "is not as bark writes it and stays: take it out by hand if it shall go.";
        home.ends(&["--remove"], 0, &format!("{NOT}{named} {stays}\n"));
    }
}

/// From an install in another place, or a bark that has moved.
#[test]
fn a_file_for_another_bark_is_replaced_and_said() {
    let home = Home::new();
    home.write(&script(OLD));
    fs::set_permissions(home.file(), fs::Permissions::from_mode(0o666)).unwrap();
    let shown = home.shows();
    let replaces = "\nIt would take the place of the file of bark that is there now, which starts another bark.\n";
    assert!(shown.ends_with(replaces), "{shown}");
    let replaced = "It took the place of a file of bark that started another bark.\n";
    assert_eq!(home.works(&["--write"]), home.now(replaced));
    assert_eq!(home.written(), Some(home.own()));
    // Nobody else may write what pi runs.
    let mode = fs::metadata(home.file()).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
}

/// Somebody keeps such files in one place. bark writes nothing through a link, and puts none of its files in the
/// place of one.
#[test]
fn a_link_is_not_written_through() {
    let home = Home::new();
    let kept = home.path("other/kept.js");
    fs::create_dir(home.path(".pi/agent/extensions")).unwrap();
    symlink(&kept, home.file()).unwrap();

    fs::write(&kept, script(OLD)).unwrap();
    home.refuses(&format!(
        "{} is a link, so nothing changed: take it away, and then run this again",
        home.file().display()
    ));
    fs::write(&kept, home.own()).unwrap();
    home.says_yes();
    home.ends(&[], 3, &home.already());
    let was = format!(
        "{} was a link. The file that it led to is still there.\n",
        home.file().display()
    );
    assert_eq!(home.works(&["--remove"]), home.gone(&was));
    assert!(!home.file().is_symlink());
    assert_eq!(fs::read_to_string(&kept).unwrap(), home.own());
}

/// The whole folder may be one: the file goes into the folder that it leads to.
#[test]
fn a_folder_behind_a_link_is_a_folder() {
    let home = Home::new();
    fs::create_dir(home.path("other/extensions")).unwrap();
    symlink(
        home.path("other/extensions"),
        home.path(".pi/agent/extensions"),
    )
    .unwrap();
    assert_eq!(home.works(&["--write"]), home.now(""));
    let there = fs::read_to_string(home.path("other/extensions/bark.js")).unwrap();
    assert_eq!(there, home.own());
    assert_eq!(home.works(&["--remove"]), home.gone(""));
    assert!(home.path(".pi/agent/extensions").is_symlink());
}

#[test]
fn without_pi_it_adds_nothing_and_takes_out_what_it_can() {
    let absent = "bark finds no pi: `pi` is not on the PATH.";
    let home = Home::new().without_pi();
    home.ends(&[], 4, &format!("{absent}\n"));
    let why = "bark: `pi` is not on the PATH, so nothing changed. Is pi installed?\n";
    let before = home.all();
    assert_eq!(home.fails(&["--write"]), why);
    assert_eq!(home.all(), before);
    let none = format!("{absent} Nothing of bark is in its settings.\n");
    home.ends(&["--remove"], 4, &none);

    // Whatever the files hold: there is no pi, and that is the first thing to say.
    home.serves("zebra");
    home.write("zebra");
    home.ends(&[], 4, &format!("{absent}\n"));

    // Somebody else's is no reason for a fault, and is named.
    fs::remove_file(home.servers()).unwrap();
    let stays = format!(
        "{} is not as bark writes it and stays: take it out by hand if it shall go.\n",
        home.file().display()
    );
    home.ends(&["--remove"], 0, &format!("{none}{stays}"));

    // All is there already, and nothing needs pi.
    home.write(&home.own());
    home.says_yes();
    home.ends(&[], 3, &home.already());
    home.ends(&["--write"], 0, &home.already());

    // Only pi takes its entry out.
    home.serves(&servers(&[entry("bark", OLD, "")]));
    let left = format!(
        "bark: `pi` is not on the PATH, and only pi takes a server out: the one of bark is still in {}. Take it out \
        there by hand, or run this again where there is a `pi`",
        home.servers().display()
    );
    assert_eq!(
        home.fails(&["--remove"]),
        format!(
            "{left}. The file is out. Waking is off: {} is deleted.\n",
            home.switch().display()
        )
    );
    assert_eq!(home.written(), None);
    assert_eq!(
        home.fails(&["--remove"]),
        format!("{left}. Nothing changed\n")
    );
    // Only the switch goes.
    home.says_yes();
    assert_eq!(
        home.fails(&["--remove"]),
        format!("{left}. {}", home.is_off())
    );

    fs::remove_file(home.servers()).unwrap();
    home.write(&home.own());
    assert_eq!(home.works(&["--remove"]), GONE);
}

/// `pi` fails at its work when bark is to go out.
#[test]
fn when_pi_keeps_the_entry_the_file_goes_and_it_says_so() {
    let home = Home::new();
    home.serves(&servers(&[entry("bark", OLD, "")]));
    // pi ran, and bark does not know what it did: it does not say that nothing changed.
    for (has_file, ends) in [(true, ". The file is out"), (false, "")] {
        if has_file {
            home.write(&home.own());
        }
        let ran = run(home.command(&["--remove"]).env("PI_DOES_NOTHING", "1"));
        let why = format!(
            "bark: `pi mcp remove bark` reported no error. The server of bark is still in {}{ends}\n",
            home.servers().display()
        );
        assert_eq!(failed(&ran), why);
        assert_eq!(home.written(), None);
    }
    let ran = run(home
        .command(&["--remove"])
        .env("PI_FIRST", "echo zebra > \"$file\""));
    let cannot = "so bark cannot tell whether its server is still in it\n";
    assert!(failed(&ran).ends_with(cannot), "{ran:?}");
}

/// The folder where somebody stands may be the repository of somebody else, with a `pi` in it.
#[test]
fn it_never_starts_a_pi_from_the_folder_where_somebody_stands() {
    let home = Home::new().without_pi();
    write_program(&home.path("other/pi"), PI);
    home.serves(&servers(&[entry("bark", &home.bark(), "")]));
    for path in ["", ".", ":/usr/bin:/bin", "../other:/usr/bin:/bin"] {
        let ran = run(home.command(&[]).env("PATH", path));
        assert_eq!(ran.status.code(), Some(4), "{path:?}: {ran:?}");
        failed(&run(home.command(&["--write"]).env("PATH", path)));
        failed(&run(home.command(&["--remove"]).env("PATH", path)));
    }
    assert_eq!(home.calls(), "");
}

/// pi keeps all of its own there, and starts with the same variable.
#[test]
fn it_goes_where_pi_keeps_its_files() {
    let home = Home::new();
    let place = home.path("other/agent");
    fs::create_dir(&place).unwrap();
    let from = home
        .path("other/agent")
        .into_os_string()
        .into_string()
        .unwrap();
    for (named, folder) in [
        (from.as_str(), "other/agent"),
        ("~/other/agent", "other/agent"),
        ("~", ""),
        ("", ".pi/agent"),
    ] {
        let there = home.path(folder);
        let servers_there = there.join("mcp.json");
        fs::write(&servers_there, servers(&[entry("bark", &home.bark(), "")])).unwrap();
        let ran = run(home.command(&["--write"]).env("PI_CODING_AGENT_DIR", named));
        assert!(said(&ran).starts_with(NOW), "{named:?}");
        let file = there.join("extensions/bark.js");
        assert_eq!(fs::read_to_string(&file).unwrap(), home.own(), "{named:?}");
        assert_eq!(fs::read_to_string(&servers_there).unwrap(), servers(&[]));
        said(&run(home
            .command(&["--remove"])
            .env("PI_CODING_AGENT_DIR", named)));
        assert!(!file.exists(), "{named:?}");
    }
    // pi looks for these from the folder that it is started in, which is another one each time.
    for named in ["agent", "./agent", "~other/agent", "file:///x"] {
        for args in [&[][..], &["--write"], &["--remove"]] {
            let before = home.all();
            let ran = run(home.command(args).env("PI_CODING_AGENT_DIR", named));
            let why = "bark: PI_CODING_AGENT_DIR is not a full path, so nothing changed\n";
            assert_eq!(failed(&ran), why, "{named:?}");
            assert_eq!(home.all(), before);
        }
    }
    for lost in [None, Some(""), Some("other")] {
        let mut command = home.command(&["--write"]);
        match lost {
            None => command.env_remove("HOME"),
            Some(home) => command.env("HOME", home),
        };
        assert_eq!(
            failed(&run(&mut command)),
            "bark: HOME is not a full path, so nothing changed\n"
        );
    }
}

/// The path is somebody's, and the file is code: nothing in a path may end the text that it stands in.
#[test]
fn no_path_of_bark_becomes_code() {
    for folder in [
        "with space",
        "quote\"; zebra(); \"",
        "it's",
        "back\\slash\\",
        "line\nbreak",
        "tab\tand\u{1b}[31m",
        "${HOME} $PATH `id`",
        "\u{2028}\u{2029}\u{9b}",
        "жук 蜂",
        "*/ // <!--",
    ] {
        let home = Home::new();
        let bark = home.path("other").join(folder).join("bark");
        fs::create_dir_all(bark.parent().unwrap()).unwrap();
        write_program(&bark, "#!/bin/sh\n");
        let named = bark.to_str().unwrap();
        let shown = home.works(&["--bark", named]);
        assert!(home.works(&["--bark", named, "--write"]).starts_with(NOW));
        let written = home.written().unwrap();
        // What somebody says yes to is what is written.
        assert!(shown.contains(&written), "{shown}");
        let (before, after) = SCRIPT.split_once("\"/the/path/of/bark\"").unwrap();
        let path = written.strip_prefix(before).unwrap();
        let path = path.strip_suffix(after).unwrap();
        assert_eq!(serde_json::from_str::<String>(path).unwrap(), named);
        let is_shown = |it: char| it == ' ' || it.is_ascii_graphic() || it.is_alphanumeric();
        assert!(path.chars().all(is_shown), "{path}");
        // It knows it again.
        home.ends(&["--bark", named], 3, &home.already());
        assert_eq!(home.works(&["--remove"]), home.gone(""));
    }
}

#[test]
fn it_says_what_is_wrong_with_the_bark_that_somebody_named() {
    let home = Home::new();
    write_program(&home.path("bin/other"), "#!/bin/sh\n");
    fs::write(home.path("other/bark"), "").unwrap();
    fs::create_dir_all(home.path("other/folder/bark")).unwrap();
    let odd = home.path("other").join(OsStr::from_bytes(b"\xff"));
    // Not every disk takes such a name, as on a Mac.
    let has_odd = fs::create_dir(&odd).is_ok();
    if has_odd {
        write_program(&odd.join("bark"), "#!/bin/sh\n");
    }
    for (bark, why) in [
        (PathBuf::from("bin/bark"), "is not a full path"),
        (home.path("nowhere/bark"), "is not there"),
        (home.path("other/folder/bark"), "is not a file"),
        (home.path("bin/other"), "does not have the name `bark`"),
        (home.path("other/bark"), "cannot be run"),
        (odd.join("bark"), "is not UTF-8"),
    ] {
        if bark.starts_with(&odd) && !has_odd {
            continue;
        }
        for args in [&[][..], &["--write"]] {
            let before = home.all();
            let said = failed(&run(home.command(args).arg("--bark").arg(&bark)));
            let start = format!("bark: `--bark` {why}, so nothing changed: ");
            assert!(said.starts_with(&start), "{said}");
            assert_eq!(home.all(), before);
        }
    }
    fs::remove_file(home.path("bin/bark")).unwrap();
    let why = home.fails(&["--write"]);
    let start = "bark: there is no bark next to this program: ";
    assert!(why.starts_with(start), "{why}");
    // Whoever deleted bark first still gets rid of its file.
    home.write(&script(OLD));
    assert_eq!(home.works(&["--remove"]), GONE);
}

/// It is seen before the first change, so a session never loses bark for it.
#[test]
fn where_it_cannot_write_nothing_changes() {
    let home = Home::new();
    // Root may write wherever it likes.
    if is_root(&home) {
        return;
    }
    let mode =
        |path: &Path, mode| fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
    let agent = home.path(".pi/agent");
    let folder = agent.join("extensions");
    let why = |folder: &Path| {
        format!(
            "cannot write into the folder {}, so nothing changed: give yourself the right to write there, and then \
            run this again",
            folder.display()
        )
    };
    home.serves(&servers(&[entry("bark", &home.bark(), "")]));
    mode(&agent, 0o555);
    home.refuses(&why(&agent));
    mode(&agent, 0o755);
    fs::create_dir(&folder).unwrap();
    mode(&folder, 0o555);
    home.refuses(&why(&folder));
    mode(&folder, 0o755);
    // pi writes the file of the servers in its place.
    mode(&home.servers(), 0o444);
    let cannot = format!(
        "cannot write {}, so nothing changed: give yourself the right to write it, and then run this again",
        home.servers().display()
    );
    home.refuses(&cannot);
    mode(&home.servers(), 0o644);

    // Out it goes as far as it can.
    home.write(&home.own());
    mode(&folder, 0o555);
    let left = home.fails(&["--remove"]);
    let start = format!("bark: cannot take out {}: ", home.file().display());
    assert!(left.starts_with(&start), "{left}");
    assert!(left.ends_with(". The server is out\n"), "{left}");
    mode(&folder, 0o755);
    assert_eq!(home.served(), Some(servers(&[])));
    assert_eq!(home.works(&["--remove"]), GONE);
}

#[test]
fn a_command_line_that_it_does_not_know_is_a_fault_like_any_other() {
    let home = Home::new();
    for args in [
        &["--zebra"][..],
        &["--write", "--remove"],
        &["--wake"],
        &["--no-wake"],
        &["--remove", "--wake"],
        &["--remove", "--no-wake"],
        &["--write", "--wake", "--no-wake"],
    ] {
        let ran = run(&mut home.command(args));
        assert_eq!(ran.status.code(), Some(1), "{ran:?}");
        assert_eq!((home.written(), home.turned()), (None, None), "{args:?}");
    }
    let ran = run(home.program(&home.path("bin/bark-pi")).arg("--version"));
    let version = said(&ran);
    assert!(version.starts_with("bark-pi "), "{version}");
    assert!(version.ends_with("\nbark extension 1\n"), "{version}");
}

#[test]
fn what_somebody_said_about_waking_changes_by_its_own_word_only() {
    let home = Home::new();
    let turned = || home.turned().unwrap();
    // A no from before bark was in, and bark goes in without waking for a moment.
    assert_eq!(home.works(&["--write", "--no-wake"]), home.sleeps());
    assert_eq!((home.written(), home.calls()), (None, String::new()));
    let shown = home.works(&[]);
    assert!(shown.ends_with(&home.sleeps()), "{shown}");
    let said = home.works(&["--write"]);
    assert_eq!(said, format!("{NOW}{}", home.sleeps()));
    assert_eq!(turned(), "wake = false");
    home.ends(&[], 3, &format!("{ALREADY}{}", home.sleeps()));
    home.ends(&["--write"], 0, &format!("{ALREADY}{}", home.sleeps()));

    let said = home.works(&["--write", "--wake"]);
    assert_eq!(said, format!("{}{LATER}", home.already()));
    assert_eq!(turned(), "wake = true");
    home.ends(&["--write"], 0, &home.already());
    assert_eq!(home.works(&["--write", "--no-wake"]), home.sleeps());
    assert_eq!(turned(), "wake = false");

    // It stays for when bark comes back.
    let stays = format!(
        "{GONE}Your no to waking stays in {}, for when bark comes back. Delete the file to forget it.\n",
        home.switch().display()
    );
    assert_eq!(home.works(&["--remove"]), stays);
    assert_eq!(home.written(), None);
    let said = home.works(&["--write"]);
    assert_eq!(said, format!("{NOW}{}", home.sleeps()));
    // Both at once.
    home.works(&["--remove"]);
    assert_eq!(home.works(&["--write", "--wake"]), home.now(""));
}

/// The file is that of a bark that did not wake yet, or somebody deleted the switch.
#[test]
fn a_pi_that_has_bark_gets_waking_after_a_yes() {
    let home = Home::new();
    home.write(&home.own());
    let asks = "bark is in pi, and nobody has said yet whether it may wake a window. Nothing has changed yet.\n";
    assert_eq!(home.shows(), asks);
    let said = home.works(&["--write"]);
    assert_eq!(said, format!("{}{LATER}", home.already()));
    assert_eq!(home.turned().unwrap(), "wake = true");
    assert_eq!(home.written(), Some(home.own()));
}

/// Whoever wants waking off gets that, whatever else is wrong.
#[test]
fn waking_is_turned_off_whatever_else_is_wrong() {
    type Breaks = fn(&Home);
    let wrong: [Breaks; 5] = [
        |home| fs::remove_file(home.path("bin/pi")).unwrap(),
        |home| fs::remove_file(home.path("bin/bark")).unwrap(),
        |home| home.serves("zebra"),
        |home| home.write("zebra"),
        |home| fs::write(home.path(".pi/agent/settings.json"), "zebra").unwrap(),
    ];
    for breaks in wrong {
        let home = Home::new();
        home.works(&["--write"]);
        breaks(&home);
        assert_eq!(home.works(&["--write", "--no-wake"]), home.sleeps());
        assert_eq!(home.turned().unwrap(), "wake = false");

        home.says_yes();
        let ran = run(&mut home.command(&["--remove"]));
        assert_eq!(home.turned(), None, "{ran:?}");
        let said = [ran.stdout, ran.stderr].concat();
        let said = String::from_utf8(said).unwrap();
        assert!(said.contains(home.is_off().trim_end()), "{said}");
        assert!(!said.contains("Nothing changed"), "{said}");
    }
}

/// bark wakes only with a file that it can turn off itself, so what is somebody's wakes nobody and stays.
#[test]
fn a_switch_that_is_somebodys_stays_and_wakes_nobody() {
    let home = Home::new();
    home.write(&home.own());
    let named = home.switch().display().to_string();
    let theirs = home.path("other/theirs.toml");
    fs::write(&theirs, "wake = true\n").unwrap();
    let more = |home: &Home| fs::write(home.switch(), "wake = true\nzebra = 1\n").unwrap();
    let link = |home: &Home| symlink(home.path("other/theirs.toml"), home.switch()).unwrap();
    type Lays = fn(&Home);
    let odd: [(Lays, &str); 2] = [(more, "holds more than bark writes"), (link, "is a link")];
    for (lays, why) in odd {
        let _ = fs::remove_file(home.switch());
        lays(&home);
        let nobody = format!("bark does not wake a window of pi: {named} {why}.\n");
        home.ends(&[], 3, &format!("{ALREADY}{nobody}"));
        home.ends(&["--write"], 0, &format!("{ALREADY}{nobody}"));
        let stays = format!("{nobody}That file stays as it is.\n");
        home.ends(&["--write", "--no-wake"], 0, &stays);
        let before = home.all();
        let refused = format!("bark: {named} {why}, so nothing changed\n");
        assert_eq!(home.fails(&["--write", "--wake"]), refused);
        assert_eq!(home.all(), before);
    }
    let stays = format!("{named} is a link, so it stays. bark wakes nobody with it.\n");
    assert_eq!(home.works(&["--remove"]), format!("{GONE}{stays}"));
    assert_eq!(fs::read_to_string(theirs).unwrap(), "wake = true\n");
}

/// bark says of a window that nothing wakes it when this ends with 3, and only then.
#[test]
fn it_says_that_waking_is_off_unless_it_is_on() {
    let home = Home::new();
    let asks = |switch: Option<&str>| {
        let _ = fs::remove_file(home.switch());
        if let Some(text) = switch {
            fs::write(home.switch(), text).unwrap();
        }
        let mut command = home.program(&home.path("bin/bark-pi"));
        let ran = run(command.args(["wake", "--ask"]));
        (ran.status.code(), String::from_utf8(ran.stderr).unwrap())
    };
    let no = "bark: a window of pi is woken by `bark-pi wait`, not by this\n";
    assert_eq!(asks(Some("wake = true\n")), (Some(1), no.into()));
    for off in [None, Some("wake = false\n"), Some("zebra")] {
        assert_eq!(asks(off), (Some(3), String::new()), "{off:?}");
    }
}

/// Nothing would wake there, and whoever turned bark off may want nothing of it now.
#[test]
fn waking_is_not_turned_on_for_a_bark_that_is_turned_off() {
    let home = Home::new();
    let off = ",\n      \"enabled\": false";
    home.serves(&servers(&[entry("bark", &home.bark(), off)]));
    let said = home.works(&["--write"]);
    assert!(said.ends_with(&home.sleeps()), "{said}");
    assert_eq!(home.turned(), None);
    let on = format!(
        "Waking is turned on, in {}. bark is turned off in pi, so no window is woken.\n",
        home.switch().display()
    );
    let said = home.works(&["--write", "--wake"]);
    assert!(said.ends_with(&on), "{said}");
    assert_eq!(home.turned().unwrap(), "wake = true");
}

/// Somebody may say no while pi takes the entry out, in another window.
#[test]
fn what_somebody_says_about_waking_meanwhile_stays() {
    let home = Home::new();
    home.serves(&servers(&[entry("bark", &home.bark(), "")]));
    let first = "echo 'wake = false' > \"$place/bark.toml\"";
    let said = said(&run(home.command(&["--write"]).env("PI_FIRST", first)));
    assert!(said.ends_with(&home.sleeps()), "{said}");
    assert_eq!(home.turned().unwrap(), "wake = false");
}

/// bark is in then, and that is said.
#[test]
fn where_the_switch_cannot_be_written_it_says_what_is_done() {
    let home = Home::new();
    if is_root(&home) {
        return;
    }
    fs::create_dir(home.path(".pi/agent/extensions")).unwrap();
    let agent = home.path(".pi/agent");
    fs::set_permissions(&agent, fs::Permissions::from_mode(0o555)).unwrap();
    let why = home.fails(&["--write"]);
    fs::set_permissions(&agent, fs::Permissions::from_mode(0o755)).unwrap();
    let start = format!(
        "bark: bark is in pi, but wakes no window: cannot write {}: ",
        home.switch().display()
    );
    assert!(why.starts_with(&start), "{why}");
    assert_eq!((home.written(), home.turned()), (Some(home.own()), None));
}
