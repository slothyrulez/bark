//! `bark-opencode setup`, against a home and an `opencode` of its own. Never against the real ones.

use std::fs;
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _, symlink};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use bark_testkit::process::{copy_program, make_pipe, run, write_program};
use tempfile::TempDir;

const PROGRAM: &str = env!("CARGO_BIN_EXE_bark-opencode");
/// The texts that it writes, the first but for the path of bark.
const SERVER: &str = include_str!("../src/server.js");
const WINDOW: &str = include_str!("../src/tui.js");

const NOW: &str = "bark is in OpenCode now. A window that is open now has it in a few seconds.\n";
const ALREADY: &str = "bark is already in OpenCode.\n";
const NOT: &str = "bark is not in OpenCode.\n";
const GONE: &str =
    "bark is no longer in OpenCode. A window that is open now is without it in a few seconds.\n";
const LATER: &str = "A session that is open now is woken once its next turn has ended.\n";
const NO_OPENCODE: &str = "bark finds no OpenCode: `opencode` is not on the PATH.";

/// A file as `opencode mcp add --global` leaves it, with something else of its user in it.
fn servers(entries: &[(&str, &str)]) -> String {
    let entry = |(name, more): &(&str, &str)| {
        format!(
            "      \"{name}\": {{\n        \"type\": \"local\",\n        \"command\": [\n          {more}\n        ]\n      }}"
        )
    };
    let entries: Vec<_> = entries.iter().map(entry).collect();
    format!(
        "{{\n  \"model\": \"a/b\",\n  \"mcp\": {{\n    \"servers\": {{\n{}\n    }}\n  }},\n  \"share\": \"no, \\\"bark\\\"\"\n}}\n",
        entries.join(",\n")
    )
}

struct Home {
    root: TempDir,
}

impl Home {
    /// With an `opencode`, a bark, and this program next to that bark.
    fn new() -> Self {
        // Without a link in it, as the program names it: on a Mac the folder for temporary files is one.
        let place = std::env::temp_dir().canonicalize().unwrap();
        let home = Self {
            root: tempfile::tempdir_in(place).unwrap(),
        };
        for folder in ["bin", "other", ".config/opencode"] {
            fs::create_dir_all(home.path(folder)).unwrap();
        }
        home.opencode("opencode v2.6.7");
        write_program(&home.path("bin/bark"), "#!/bin/sh\n");
        copy_program(Path::new(PROGRAM), &home.path("bin/bark-opencode"));
        home
    }

    /// With one that says this about its version, and does nothing else.
    fn opencode(&self, version: &str) {
        let text = format!(
            "#!/bin/sh\n[ \"$*\" = --version ] || echo \"$*\" >> \"$HOME/calls\"\necho '{version}'\n"
        );
        write_program(&self.path("bin/opencode"), &text);
    }

    fn without_opencode(self) -> Self {
        fs::remove_file(self.path("bin/opencode")).unwrap();
        self
    }

    fn path(&self, name: &str) -> PathBuf {
        self.root.path().join(name)
    }

    fn text(&self, name: &str) -> String {
        self.path(name).into_os_string().into_string().unwrap()
    }

    /// Something in OpenCode's folder, as it is said.
    fn of(&self, name: &str) -> String {
        self.text(&format!(".config/opencode/{name}"))
    }

    fn write(&self, name: &str, text: &str) {
        let file = self.of(name);
        fs::create_dir_all(Path::new(&file).parent().unwrap()).unwrap();
        fs::write(file, text).unwrap();
    }

    fn read(&self, name: &str) -> Option<String> {
        fs::read_to_string(self.of(name)).ok()
    }

    /// The two files for a bark, as they lie there.
    fn put(&self, bark: &str) {
        self.write("plugins/bark/server.js", &server(bark));
        self.write("plugins/bark/tui.js", WINDOW);
    }

    #[track_caller]
    fn is_in(&self) {
        let own = server(&self.text("bin/bark"));
        assert_eq!(self.read("plugins/bark/server.js"), Some(own));
        assert_eq!(self.read("plugins/bark/tui.js").as_deref(), Some(WINDOW));
        // Nothing else lies there.
        let beside = fs::read_dir(self.of("plugins/bark")).unwrap();
        assert_eq!(beside.count(), 2);
    }

    /// A program that finds this home and this `opencode`, and nothing of the real ones.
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
        let mut command = self.program(&self.path("bin/bark-opencode"));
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

    /// The plan that it shows without an option, which changes nothing. It ends with what a yes costs, which is not in
    /// here.
    #[track_caller]
    fn shows(&self) -> String {
        let before = self.all();
        let shown = self.works(&[]);
        assert_eq!(self.all(), before);
        let will = format!("\n{}", self.will_wake());
        let plan = shown.strip_suffix(&will);
        plan.unwrap_or_else(|| panic!("{shown}")).to_owned()
    }

    /// What the switch says, without the lines for its reader.
    fn turned(&self) -> Option<String> {
        let text = self.read("bark.toml")?;
        let says: Vec<_> = text.lines().filter(|it| !it.starts_with('#')).collect();
        Some(says.join("\n"))
    }

    fn will_wake(&self) -> String {
        format!(
            "bark will then wake an idle session of OpenCode when mail comes for it. Each time is a turn on your \
            account. `bark-opencode setup --write --no-wake` turns that off, now or later, in {}.\n",
            self.of("bark.toml")
        )
    }

    fn wakes(&self) -> String {
        format!(
            "bark wakes an idle session of OpenCode when mail comes for it. Each time is a turn on your account. \
            `bark-opencode setup --write --no-wake` turns that off, in {}.\n",
            self.of("bark.toml")
        )
    }

    fn sleeps(&self) -> String {
        format!(
            "bark does not wake a session of OpenCode: it hears of its mail at your next prompt. `bark-opencode setup \
            --write --wake` turns that on, in {}.\n",
            self.of("bark.toml")
        )
    }

    /// What `--write` says, with this about the rest.
    fn now(&self, rest: &str) -> String {
        format!("{NOW}{rest}{}", self.wakes())
    }

    fn already(&self) -> String {
        format!("{ALREADY}{}", self.wakes())
    }

    fn is_off(&self) -> String {
        format!("Waking is off: {} is deleted.\n", self.of("bark.toml"))
    }

    fn says_yes(&self) {
        self.write("bark.toml", "wake = true\n");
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

/// The file of the service for a bark with a plain path.
fn server(bark: &str) -> String {
    SERVER.replace("/the/path/of/bark", bark)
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
fn without_an_option_it_shows_what_it_would_write_and_changes_nothing() {
    let home = Home::new();
    let expected = format!(
        "bark needs a plugin in OpenCode. Nothing has changed yet.\n\n\
        It is two files in {}, which OpenCode loads by itself:\n\n\
        - `server.js` gives each session the tools of bark, and starts a turn when mail comes\n\
        - `tui.js` tells the other one which session a window shows\n\n\
        `bark-opencode setup --files` shows them whole.\n",
        home.of("plugins/bark")
    );
    assert_eq!(home.shows(), expected);
    let whole = format!(
        "{}:\n\n{}\n{}:\n\n{WINDOW}",
        home.of("plugins/bark/server.js"),
        server(&home.text("bin/bark")),
        home.of("plugins/bark/tui.js"),
    );
    home.ends(&["--files"], 0, &whole);
}

#[test]
fn it_writes_the_files_and_takes_them_out_again() {
    let home = Home::new();
    assert_eq!(home.works(&["--write"]), home.now(""));
    home.is_in();
    for name in ["server.js", "tui.js"] {
        let file = home.of(&format!("plugins/bark/{name}"));
        let mode = fs::metadata(file).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }
    assert_eq!(home.turned().unwrap(), "wake = true");

    home.ends(&[], 3, &home.already());
    home.ends(&["--write"], 0, &home.already());
    let gone = format!("{GONE}{}", home.is_off());
    assert_eq!(home.works(&["--remove"]), gone);
    // Nor the folder, which is bark's too.
    assert!(!home.path(".config/opencode/plugins/bark").exists());
    assert!(home.path(".config/opencode/plugins").exists());
    home.ends(&["--remove"], 0, NOT);
    // It has no command for any of this.
    assert!(!home.path("calls").exists());
}

/// Also where OpenCode has not started yet and made nothing.
#[test]
fn it_makes_the_folders_that_are_missing() {
    let home = Home::new();
    fs::remove_dir_all(home.path(".config")).unwrap();
    assert_eq!(home.works(&["--write"]), home.now(""));
    home.is_in();
}

#[test]
fn what_somebody_else_has_in_that_folder_stays() {
    let home = Home::new();
    home.put(&home.text("bin/bark"));
    home.write("plugins/bark/notes.txt", "mine");
    assert_eq!(home.works(&["--remove"]), GONE);
    assert_eq!(home.read("plugins/bark/notes.txt").unwrap(), "mine");
}

/// As `opencode` finds it.
#[test]
fn it_goes_by_the_variables_that_name_the_folder() {
    for (own, xdg, place) in [
        (None, Some("xdg"), "xdg/opencode"),
        (Some("own"), Some("xdg"), "own"),
        (Some("own"), None, "own"),
        (Some(""), Some(""), ".config/opencode"),
    ] {
        let home = Home::new();
        let mut command = home.command(&["--write"]);
        for (name, value) in [("OPENCODE_CONFIG_DIR", own), ("XDG_CONFIG_HOME", xdg)] {
            if let Some(value) = value {
                let value = if value.is_empty() {
                    String::new()
                } else {
                    home.text(value)
                };
                command.env(name, value);
            }
        }
        said(&run(&mut command));
        for name in ["plugins/bark/server.js", "plugins/bark/tui.js", "bark.toml"] {
            assert!(home.path(place).join(name).exists(), "{place} {name}");
        }
    }
    let home = Home::new();
    for name in ["OPENCODE_CONFIG_DIR", "XDG_CONFIG_HOME", "HOME"] {
        let mut command = home.command(&["--write"]);
        let why = failed(&run(command.env(name, "a/b")));
        let odd = format!("bark: {name} is not a full path, so nothing changed\n");
        assert_eq!(why, odd);
    }
}

/// The page told people to add this. With it, a second bark runs for each folder.
#[test]
fn an_entry_of_this_bark_goes_and_the_file_from_before_is_kept() {
    let home = Home::new();
    let bark = format!("\"{}\",\n          \"mcp\"", home.text("bin/bark"));
    let (zeta, alpha) = (("zeta", "\"z\", \"}\""), ("alpha", "\"a\""));
    for (had, left) in [
        // The last, the first, one in the middle.
        (servers(&[zeta, ("bark", &bark)]), servers(&[zeta])),
        (servers(&[("bark", &bark), zeta]), servers(&[zeta])),
        (
            servers(&[alpha, ("bark", &bark), zeta]),
            servers(&[alpha, zeta]),
        ),
        // The only one, as OpenCode wrote it before 2.0, and in one line.
        (
            servers(&[("bark", &bark)]),
            servers(&[]).replace("{\n\n    }", "{}"),
        ),
        (
            format!(
                "{{\"mcp\":{{\"bark\":{{\"type\":\"local\",\"command\":[{bark}],\"enabled\":true}},\"z\":{{}}}}}}"
            ),
            "{\"mcp\":{\"z\":{}}}".into(),
        ),
        // Both, and the names written in another way.
        (
            format!(
                "{{\"mcp\":{{\"servers\":{{\"b\\u0061rk\":{{\"command\":[{bark}],\"disabled\":false}}}},\"bark\":{{\"command\":[{bark}]}}}}}}"
            ),
            "{\"mcp\":{\"servers\":{}}}".into(),
        ),
    ] {
        for name in ["opencode.json", "opencode.jsonc"] {
            let home = &home;
            home.write(name, &had);
            fs::set_permissions(home.of(name), fs::Permissions::from_mode(0o640)).unwrap();
            let (file, copy) = (home.of(name), home.of(&format!("{name}.before-bark")));
            let shown = home.shows();
            let goes = format!(
                "\nThe server `bark` in {file} would go: with it, a second bark runs for each folder. bark takes it out \
                itself, and keeps the file as it is now in {copy}.\n"
            );
            assert!(
                shown.starts_with("bark needs a plugin in OpenCode. "),
                "{shown}"
            );
            assert!(shown.ends_with(&goes), "{shown}");

            let gone = format!(
                "The server `bark` is gone from {file}: the plugin does its work. The file from before is {copy}.\n"
            );
            assert_eq!(home.works(&["--write"]), home.now(&gone));
            home.is_in();
            assert_eq!(home.read(name).unwrap(), left, "{had}");
            assert_eq!(home.read(&format!("{name}.before-bark")).unwrap(), had);
            for file in [&file, &copy] {
                let mode = fs::metadata(file).unwrap().permissions().mode();
                assert_eq!(mode & 0o777, 0o640);
            }
            home.ends(&[], 3, &home.already());
            home.works(&["--remove"]);
            // What it took out does not come back by itself.
            assert_eq!(home.read(name).unwrap(), left);
            fs::remove_file(file).unwrap();
            fs::remove_file(copy).unwrap();
        }
    }
}

/// The plugin is there and somebody added the entry again. A copy of before is never written over.
#[test]
fn an_entry_that_came_back_goes_too() {
    let home = Home::new();
    home.put(&home.text("bin/bark"));
    let bark = format!("\"{}\", \"mcp\"", home.text("bin/bark"));
    home.write("opencode.json", &servers(&[("bark", &bark)]));
    home.write("opencode.json.before-bark", "older");
    symlink("nowhere", home.of("opencode.json.before-bark.2")).unwrap();
    let shown = home.shows();
    let there = format!(
        "bark needs a change in OpenCode. Nothing has changed yet.\n\nThe plugin is there already, in {}.\n\nThe server ",
        home.of("plugins/bark")
    );
    assert!(shown.starts_with(&there), "{shown}");
    let third = home.of("opencode.json.before-bark.3");
    assert!(
        shown.ends_with(&format!("as it is now in {third}.\n")),
        "{shown}"
    );
    assert!(home.works(&["--write"]).starts_with(NOW));
    assert_eq!(home.read("opencode.json.before-bark").unwrap(), "older");
    assert!(fs::read_to_string(third).unwrap().contains("/bin/bark"));
}

/// From an install in another place, or written by hand. It is a bark's all the same.
#[test]
fn an_entry_of_another_bark_goes_too_and_is_named() {
    for (command, now, was) in [
        (
            "/old/place/bark",
            "starts another bark",
            "started another bark",
        ),
        (
            "bark",
            "starts a bark without a full path",
            "started a bark without a full path",
        ),
    ] {
        let home = Home::new();
        let entry = format!("\"{command}\", \"mcp\"");
        home.write("opencode.json", &servers(&[("bark", &entry)]));
        let file = home.of("opencode.json");
        let shown = home.shows();
        let goes = format!("\nThe server `bark` in {file} {now}, and would go: with it, ");
        assert!(shown.contains(&goes), "{shown}");
        let gone = format!("\nThe server `bark`, which {was}, is gone from {file}: ");
        let said = home.works(&["--write"]);
        assert!(said.contains(&gone), "{said}");
        home.is_in();
    }
}

/// Some editors begin a file with a mark that nobody sees. OpenCode reads past it.
#[test]
fn a_mark_at_the_start_of_the_file_stays() {
    let home = Home::new();
    let bark = format!("\"{}\", \"mcp\"", home.text("bin/bark"));
    let marked = |entries: &[(&str, &str)]| format!("\u{feff}{}", servers(entries));
    let before = marked(&[("bark", &bark)]);
    home.write("opencode.json", &before);
    home.works(&["--write"]);
    home.is_in();
    let empty = marked(&[]).replace("{\n\n    }", "{}");
    assert_eq!(home.read("opencode.json"), Some(empty));
    assert_eq!(home.read("opencode.json.before-bark"), Some(before));
}

/// A new file in the place of one name would leave the other one with the old text.
#[test]
fn a_file_with_a_second_name_stops_it() {
    let home = Home::new();
    let bark = format!("\"{}\", \"mcp\"", home.text("bin/bark"));
    let before = servers(&[("bark", &bark)]);
    home.write("opencode.json", &before);
    fs::hard_link(home.of("opencode.json"), home.of("dotfile")).unwrap();
    home.refuses(&format!(
        "bark does not take its server out of {}, which has a second name, a hard link, so nothing changed: take out `bark` \
        under `mcp.servers` there, and then run this again",
        home.of("opencode.json")
    ));
    assert_eq!(home.read("dotfile"), Some(before));
}

/// Where bark cannot take the entry out and leave everything else as it is, its user does it.
#[test]
fn a_file_that_bark_does_not_change_stops_it() {
    let bark = |home: &Home| format!("\"{}\", \"mcp\"", home.text("bin/bark"));
    let comments = "has comments, or a comma after the last value";
    let twice = "is written in a way that bark does not change";
    let refuses = |home: &Home, name: &str, what: &str, place: &str| {
        home.refuses(&format!(
            "bark does not take its server out of {}, which {what}, so nothing changed: take out `bark` under `{place}` \
            there, and then run this again",
            home.of(name)
        ));
        // Going out goes as far as it can.
        home.put(&home.text("bin/bark"));
        let had = home.read(name);
        let why = home.fails(&["--remove"]);
        let left = format!(
            "bark: bark does not take its server out of {}, which {what}: take out `bark` under `{place}` there. The \
            plugin is out\n",
            home.of(name)
        );
        assert_eq!(why, left);
        assert_eq!(home.read(name), had);
        assert!(!home.path(".config/opencode/plugins/bark").exists());
    };
    for (from, to) in [
        ("{\n  \"model\"", "{\n  // mine\n  \"model\""),
        ("\"mcp\": {", "\"mcp\": /* \"bark\" */ {"),
        ("    }\n  },", "    },\n  },"),
    ] {
        let home = Home::new();
        let text = servers(&[("bark", &bark(&home))]).replacen(from, to, 1);
        home.write("opencode.jsonc", &text);
        refuses(&home, "opencode.jsonc", comments, "mcp.servers");
    }
    // Which of two with one name counts is not for bark to say.
    let home = Home::new();
    let entry = format!("\"bark\":{{\"command\":[{}]}}", bark(&home));
    home.write("opencode.json", &format!("{{\"mcp\":{{{entry},{entry}}}}}"));
    refuses(&home, "opencode.json", twice, "mcp");

    let home = Home::new();
    let text = servers(&[("bark", &bark(&home))]);
    fs::write(home.path("other/mine.json"), &text).unwrap();
    symlink(home.path("other/mine.json"), home.of("opencode.json")).unwrap();
    refuses(&home, "opencode.json", "is a link", "mcp.servers");
}

/// Comments are no fault where bark has nothing to change.
#[test]
fn what_opencode_reads_it_reads_too() {
    for text in [
        "{}",
        "// mine\n{\n  /* all\n  of it */ \"mcp\": {\"servers\": {\"a\": {\"url\": \"http://a/*\"},},},\n}\n",
        "{\"mcp\": {}, \"plugins\": [\"a\", {\"package\": \"b\"}, \"-c\",]}",
        "{\"mcp\": 7, \"plugins\": \"bark\"}",
    ] {
        let home = Home::new();
        home.write("opencode.jsonc", text);
        assert_eq!(home.works(&["--write"]), home.now(""), "{text}");
        assert_eq!(home.read("opencode.jsonc").unwrap(), text);
    }
}

/// Without knowing what is in it, bark cannot say that its plugin is what OpenCode goes by.
#[test]
fn a_file_that_it_cannot_read_stops_it() {
    for name in ["opencode.json", "opencode.jsonc", "cli.json"] {
        let home = Home::new();
        home.write(name, "{\n  zebra\n}");
        let odd = format!(
            "{} is not the JSON that OpenCode keeps there, at line 2",
            home.of(name)
        );
        home.refuses(&format!("{odd}, so nothing changed"));
        let file = home.of(name);
        fs::remove_file(&file).unwrap();
        make_pipe(Path::new(&file));
        home.refuses(&format!("{file} is not a file, so nothing changed"));
        fs::remove_file(&file).unwrap();
        symlink("nowhere", &file).unwrap();
        home.refuses(&format!("{file} is a link to nothing, so nothing changed"));
    }
    // What is bark's alone goes all the same.
    let home = Home::new();
    home.put(&home.text("bin/bark"));
    home.write("opencode.json", "zebra");
    let why = format!(
        "bark: {} is not the JSON that OpenCode keeps there, at line 1, so bark cannot tell whether its server is in it. \
        The plugin is out\n",
        home.of("opencode.json")
    );
    assert_eq!(home.fails(&["--remove"]), why);
    assert!(!home.path(".config/opencode/plugins/bark").exists());
}

#[test]
fn a_server_of_somebody_else_stays_and_stops_it() {
    for (entry, why) in [
        ("7", "it is not an object"),
        (
            "{\"type\": \"remote\", \"url\": \"zebra\"}",
            "it is not a local one",
        ),
        ("{\"type\": \"local\"}", "it has no list `command`"),
        ("{\"command\": []}", "its `command` is empty"),
        ("{\"command\": [7]}", "its `command` is not a list of words"),
        (
            "{\"command\": [\"/a/zebra\", \"mcp\"]}",
            "its `command` is another program",
        ),
        (
            "{\"command\": [\"/a/bark\", \"mcp\", \"--thread\"]}",
            "its `command` is not `bark mcp` alone",
        ),
    ] {
        for (text, place) in [
            (
                format!("{{\"mcp\": {{\"servers\": {{\"bark\": {entry}}}}}}}"),
                "mcp.servers",
            ),
            (format!("{{\"mcp\": {{\"bark\": {entry}}}}}"), "mcp"),
        ] {
            let home = Home::new();
            home.write("opencode.json", &text);
            let what = format!(
                "the server `bark` under `{place}` in {} is not bark's ({why})",
                home.of("opencode.json")
            );
            home.refuses(&format!(
                "{what}, so nothing changed: give it another name there or take it out by hand, and then run this again"
            ));
            let stays = what.replacen('t', "T", 1);
            let stays = format!("{stays} and stays: take it out by hand if it shall go.\n");
            home.ends(&["--remove"], 0, &format!("{NOT}{stays}"));
        }
    }
}

/// Somebody set more in it: only `--remove` takes that out.
#[test]
fn an_entry_that_the_plugin_does_not_stand_for_stops_it() {
    let home = Home::new();
    let more = "\"environment\": {\"TOKEN\": \"zebra\"}, \"timeout\": 7, \"a b\": 1";
    let entry = format!(
        "{{\"command\": [\"{}\", \"mcp\"], {more}}}",
        home.text("bin/bark")
    );
    let text = format!("{{\"mcp\": {{\"servers\": {{\"bark\": {entry}}}}}}}");
    home.write("opencode.json", &text);
    let file = home.of("opencode.json");
    let keys = "`environment`, `timeout`, a key that is no plain word";
    let why = home.fails(&["--write"]);
    let (what, then) = why.split_once(" has ").unwrap();
    assert_eq!(what, format!("bark: the server `bark` in {file}"));
    for key in keys.split(", ") {
        assert!(then.contains(key), "{why}");
    }
    let end = ", which bark's plugin would not keep, so nothing changed: `bark setup opencode --remove` takes it out, and \
        then run this again\n";
    assert!(then.ends_with(end) && !then.contains("zebra"), "{why}");
    let said = home.works(&["--remove"]);
    assert!(said.starts_with(GONE), "{said}");
    assert!(said.contains(", which bark does not write. "), "{said}");
    assert_eq!(
        home.read("opencode.json").unwrap(),
        "{\"mcp\": {\"servers\": {}}}"
    );
    assert_eq!(home.read("opencode.json.before-bark").unwrap(), text);
}

/// Each form of the entry has its own word for that. The other one says nothing there.
#[test]
fn an_entry_that_somebody_turned_off_stays_off() {
    for (place, word, is_off) in [
        ("mcp.servers", "\"disabled\":true", true),
        ("mcp.servers", "\"enabled\":false", false),
        ("mcp", "\"enabled\":false", true),
        ("mcp", "\"disabled\":true", false),
    ] {
        let home = Home::new();
        let entry = format!(
            "\"bark\":{{\"command\":[\"{}\",\"mcp\"],{word}}}",
            home.text("bin/bark")
        );
        let text = match place {
            "mcp" => format!("{{\"mcp\":{{{entry}}}}}"),
            _ => format!("{{\"mcp\":{{\"servers\":{{{entry}}}}}}}"),
        };
        home.write("opencode.json", &text);
        home.says_yes();
        if !is_off {
            // OpenCode passes over that word, but somebody meant something by it.
            let why = home.fails(&["--write"]);
            assert!(
                why.contains(", which bark's plugin would not keep"),
                "{why}"
            );
            continue;
        }
        let off = format!(
            "bark is turned off in OpenCode: so is the server `bark` under `{place}` in {}. `bark setup opencode \
            --remove` takes that server out.\nWaking is turned on, in {}. bark is turned off in OpenCode, so no session \
            is woken.\n",
            home.of("opencode.json"),
            home.of("bark.toml")
        );
        home.ends(&[], 3, &off);
        home.ends(&["--write"], 0, &off);
        home.works(&["--remove"]);
        assert!(!home.read("opencode.json").unwrap().contains("bark"));
    }
}

/// `plugins` leaves a plugin out with a `-`, and the last entry that fits it counts, over both files.
#[test]
fn a_plugin_that_somebody_turned_off_stays_off() {
    for (one, other, window, is_off) in [
        ("[\"-bark\"]", "[]", "[]", Some("opencode.json")),
        ("[\"-ba*\"]", "[]", "[]", Some("opencode.json")),
        ("[\"-*\"]", "[\"a\"]", "[]", Some("opencode.json")),
        ("[\"-bark.*\"]", "[]", "[]", Some("opencode.json")),
        (
            "[\"-*\", {\"package\": \"bark\"}]",
            "[]",
            "[]",
            Some("opencode.json"),
        ),
        ("[\"-bark\"]", "[\"-zzz\"]", "[]", Some("opencode.json")),
        ("[\"bark\"]", "[\"-bark\"]", "[]", Some("opencode.jsonc")),
        ("[]", "[]", "[\"-bark-window\"]", Some("cli.json")),
        ("[]", "[]", "[\"-bark*\"]", Some("cli.json")),
        ("[\"-*\", \"bark\"]", "[]", "[]", None),
        ("[\"-bark\"]", "[\"bark\"]", "[]", None),
        (
            "[\"-b\", \"-barks\", \"-*rk2\", \"-bark-window\"]",
            "[]",
            "[\"-bark\"]",
            None,
        ),
    ] {
        for has_files in [false, true] {
            let home = Home::new();
            home.says_yes();
            if has_files {
                home.put(&home.text("bin/bark"));
            }
            for (name, list) in [
                ("opencode.json", one),
                ("opencode.jsonc", other),
                ("cli.json", window),
            ] {
                home.write(name, &format!("{{\"plugins\": {list}}}"));
            }
            let Some(file) = is_off else {
                let said = home.works(&["--write"]);
                assert!(said.contains(&home.wakes()), "{one} {other}: {said}");
                home.is_in();
                continue;
            };
            let off = format!(
                "bark's plugin is turned off in OpenCode: `plugins` in {} leaves it out. To turn it on, take that entry \
                out there.\nWaking is turned on, in {}. bark is turned off in OpenCode, so no session is woken.\n",
                home.of(file),
                home.of("bark.toml")
            );
            home.ends(&[], 3, &off);
            home.ends(&["--write"], 0, &off);
        }
    }
}

#[test]
fn files_for_another_bark_are_replaced_and_said() {
    let home = Home::new();
    home.put("/old/place/bark");
    let shown = home.shows();
    let place = "mail comes. It would take the place of the one of bark that is there now, which starts another bark\n";
    assert!(shown.contains(place), "{shown}");
    assert!(
        shown.contains("a window shows. It is there already\n"),
        "{shown}"
    );
    let said = "It took the place of a file of bark that started another bark.\n";
    assert_eq!(home.works(&["--write"]), home.now(said));
    home.is_in();
}

#[test]
fn a_file_that_bark_did_not_write_stays_and_stops_it() {
    for name in ["server.js", "tui.js"] {
        for text in ["", "zebra", &format!("{SERVER}\n"), &format!("{WINDOW} ")] {
            let home = Home::new();
            home.put(&home.text("bin/bark"));
            let name = format!("plugins/bark/{name}");
            home.write(&name, text);
            let what = format!("{} is not as bark writes it", home.of(&name));
            home.refuses(&format!(
                "{what}, so nothing changed: move it out of that folder, and then run this again"
            ));
            let said = home.works(&["--remove"]);
            let stays = format!("{GONE}{what} and stays: take it out by hand if it shall go.\n");
            assert_eq!(said, stays);
            assert_eq!(home.read(&name).unwrap(), text);
        }
    }
    let home = Home::new();
    fs::create_dir_all(home.of("plugins/bark/tui.js")).unwrap();
    home.refuses(&format!(
        "{} is not as bark writes it, so nothing changed: move it out of that folder, and then run this again",
        home.of("plugins/bark/tui.js")
    ));
}

/// Somebody keeps such files in one place. bark writes nothing through a link, and puts none of its files in the place
/// of one.
#[test]
fn a_link_is_not_written_through() {
    let home = Home::new();
    let own = server(&home.text("bin/bark"));
    home.put(&home.text("bin/bark"));
    let file = home.of("plugins/bark/server.js");
    fs::remove_file(&file).unwrap();
    fs::write(home.path("other/server.js"), &own).unwrap();
    symlink(home.path("other/server.js"), &file).unwrap();
    // What it leads to is right, so nothing is to do.
    home.says_yes();
    home.ends(&["--write"], 0, &home.already());
    fs::write(home.path("other/server.js"), server("/old/place/bark")).unwrap();
    home.refuses(&format!(
        "{file} is a link, so nothing changed: take it away, and then run this again"
    ));
    let said = home.works(&["--remove"]);
    let link = format!("{file} was a link. The file that it led to is still there.\n");
    assert_eq!(said, format!("{GONE}{}{link}", home.is_off()));
    assert!(home.path("other/server.js").exists());
}

#[test]
fn where_it_cannot_write_it_says_so_before_it_changes_anything() {
    let home = Home::new();
    if is_root(&home) {
        return;
    }
    let bark = format!("\"{}\", \"mcp\"", home.text("bin/bark"));
    home.write("opencode.json", &servers(&[("bark", &bark)]));
    let mode = |name: &str, mode| {
        fs::set_permissions(home.of(name), fs::Permissions::from_mode(mode)).unwrap();
    };
    mode("opencode.json", 0o400);
    home.refuses(&format!(
        "cannot write {}, so nothing changed: give yourself the right to write it, and then run this again",
        home.of("opencode.json")
    ));
    mode("opencode.json", 0o600);
    fs::create_dir_all(home.of("plugins/bark")).unwrap();
    mode("", 0o500);
    let folder = home.text(".config/opencode");
    home.refuses(&format!(
        "cannot write into the folder {folder}, so nothing changed: give yourself the right to write there, and then run \
        this again"
    ));
    mode("", 0o700);
    mode("plugins/bark", 0o500);
    home.refuses(&format!(
        "cannot write into the folder {}, so nothing changed: give yourself the right to write there, and then run this \
        again",
        home.of("plugins/bark")
    ));
    mode("plugins/bark", 0o700);
}

/// What it writes first lies beside the file for a moment, and a write that fails leaves nothing there.
#[test]
fn a_write_that_fails_changes_nothing() {
    let home = Home::new();
    let mut command = home.program(Path::new("/bin/sh"));
    let script = "trap '' XFSZ; ulimit -f 0; exec \"$0\" setup --write";
    command
        .args(["-c", script])
        .arg(home.path("bin/bark-opencode"));
    let why = failed(&run(&mut command));
    assert!(why.starts_with("bark: cannot write "), "{why}");
    assert!(why.ends_with(", so nothing changed\n"), "{why}");
    let left = fs::read_dir(home.of("plugins/bark")).unwrap();
    assert_eq!(left.count(), 0);
}

#[test]
fn without_opencode_it_says_so_and_adds_nothing() {
    let home = Home::new().without_opencode();
    home.ends(&[], 4, &format!("{NO_OPENCODE}\n"));
    let why = "bark: `opencode` is not on the PATH, so nothing changed. Is OpenCode installed?\n";
    assert_eq!(home.fails(&["--write"]), why);
    home.ends(
        &["--remove"],
        4,
        &format!("{NO_OPENCODE} Nothing of bark is in its settings.\n"),
    );
    // What it left behind goes all the same: nothing of that needs OpenCode.
    home.put(&home.text("bin/bark"));
    let bark = format!("\"{}\", \"mcp\"", home.text("bin/bark"));
    home.write("opencode.json", &servers(&[("bark", &bark)]));
    assert!(home.works(&["--remove"]).starts_with(GONE));
    assert!(!home.read("opencode.json").unwrap().contains("bin/bark"));
}

/// One before 2.0 does not load such a plugin, and there the entry is what works.
#[test]
fn an_opencode_that_is_too_old_keeps_its_entry() {
    let home = Home::new();
    let bark = format!("\"{}\", \"mcp\"", home.text("bin/bark"));
    home.write("opencode.json", &servers(&[("bark", &bark)]));
    for version in ["1.18.4", "0.9.0"] {
        home.opencode(version);
        home.refuses(&format!(
            "bark's plugin needs OpenCode 2.0 or newer, and this is {version}, so nothing changed: update OpenCode, and \
            then run this again"
        ));
    }
    // Of one before a release only the first number matters, whatever comes after it.
    home.opencode("opencode v1.19.0-dev.20260328.1");
    home.refuses(
        "bark's plugin needs OpenCode 2.0 or newer, and this is 1.19.0-dev.20260328.1, so nothing changed: update OpenCode, \
        and then run this again",
    );
    for version in [
        "opencode v2.7.0-dev.20260328.1",
        "2.7.0-beta.1",
        "3.0.0+4f1c",
    ] {
        home.opencode(version);
        home.shows();
    }
    // Nor is it known of one that says something else. What it says is shown as it is, but for what a terminal would do with it.
    let unknown = |why: &str| {
        home.refuses(&format!(
            "bark's plugin needs OpenCode 2.0 or newer, and `opencode --version` {why}, so nothing changed: see to that, or \
            update OpenCode, and then run this again"
        ));
    };
    for (says, shown) in [
        ("zebra 1", "'zebra 1'"),
        ("v1.4.2", "v1.4.2"),
        ("opencode 1.4.2", "'opencode 1.4.2'"),
        ("\n\n  1.4.2-beta of today", "'1.4.2-beta of today'"),
        ("a\u{1b}[31mb", "'a\\u{1b}[31mb'"),
    ] {
        home.opencode(says);
        unknown(&format!("names no version: {shown}"));
    }
    home.opencode("");
    unknown("says nothing");
    write_program(&home.path("bin/opencode"), "#!/not/there\n");
    unknown("does not start");
}

/// Where nothing is to do nobody asks for the version, and what bark has there goes with any.
#[test]
fn with_an_opencode_of_an_unknown_version_only_the_adding_stops() {
    let home = Home::new();
    home.works(&["--write"]);
    home.opencode("zebra 1");
    home.ends(&[], 3, &home.already());
    home.ends(&["--write"], 0, &home.already());
    home.works(&["--write", "--no-wake"]);
    home.works(&["--write", "--wake"]);
    assert!(home.works(&["--remove"]).starts_with(GONE));
}

/// The copy of the file from before goes again when the change does not come to its end.
#[test]
fn a_change_of_the_settings_that_fails_leaves_no_copy() {
    let home = Home::new();
    home.put(&home.text("bin/bark"));
    home.says_yes();
    let bark = format!("\"{}\", \"mcp\"", home.text("bin/bark"));
    home.write("opencode.json", &servers(&[("bark", &bark)]));
    let before = home.all();
    let mut command = home.program(Path::new("/bin/sh"));
    let script = "trap '' XFSZ; ulimit -f 0; exec \"$0\" setup --write";
    command
        .args(["-c", script])
        .arg(home.path("bin/bark-opencode"));
    let why = failed(&run(&mut command));
    assert!(why.contains("is still in"), "{why}");
    assert_eq!(home.all(), before);
}

#[test]
fn it_names_a_bark_only_by_its_full_path() {
    let home = Home::new();
    let other = home.text("other/bark");
    write_program(Path::new(&other), "#!/bin/sh\n");
    said(&run(&mut home.command(&["--write", "--bark", &other])));
    assert_eq!(home.read("plugins/bark/server.js"), Some(server(&other)));
    let why = home.fails(&["--write", "--bark", "other/bark"]);
    assert!(
        why.starts_with("bark: `--bark` is not a full path, so nothing changed: "),
        "{why}"
    );
}

/// A path may hold anything, and the plugin is a program: it is written as a text there, and shown as it is written.
#[test]
fn an_odd_path_does_not_become_code() {
    let home = Home::new();
    let folder = home.path("a\";\u{1b}$'");
    fs::create_dir(&folder).unwrap();
    write_program(&folder.join("bark"), "#!/bin/sh\n");
    let bark = folder.join("bark").into_os_string().into_string().unwrap();
    let shown = said(&run(&mut home.command(&["--files", "--bark", &bark])));
    assert!(!shown.contains('\u{1b}'), "{shown:?}");
    said(&run(&mut home.command(&["--write", "--bark", &bark])));
    let written = home.read("plugins/bark/server.js").unwrap();
    assert!(shown.contains(&written), "{shown}");
    let line = written
        .lines()
        .find(|it| it.starts_with("const BARK"))
        .unwrap();
    assert!(line.contains(r#"a\";\u001b$'/bark";"#), "{line}");
}

#[test]
fn waking_is_turned_off_and_on_by_itself() {
    let home = Home::new();
    assert_eq!(home.works(&["--write", "--no-wake"]), home.sleeps());
    assert_eq!(home.turned().unwrap(), "wake = false");
    // A no from before stays with a plain `--write`.
    let will = home.works(&[]);
    assert!(will.ends_with(&format!("\n\n{}", home.sleeps())) || will.ends_with(&home.sleeps()));
    assert_eq!(home.works(&["--write"]), format!("{NOW}{}", home.sleeps()));
    let on = format!("{}{LATER}", home.already());
    assert_eq!(home.works(&["--write", "--wake"]), on);
    assert_eq!(home.turned().unwrap(), "wake = true");
    home.works(&["--write", "--no-wake"]);
    let no = format!(
        "Your no to waking stays in {}, for when bark comes back. Delete the file to forget it.\n",
        home.of("bark.toml")
    );
    assert_eq!(home.works(&["--remove"]), format!("{GONE}{no}"));
}

/// bark was in before anybody was asked.
#[test]
fn where_only_the_word_about_waking_is_missing_it_asks_for_that() {
    let home = Home::new();
    home.put(&home.text("bin/bark"));
    let plan = "bark is in OpenCode, and nobody has said yet whether it may wake a session. Nothing has changed yet.\n";
    assert_eq!(home.shows(), plan);
    assert_eq!(
        home.works(&["--write"]),
        format!("{}{LATER}", home.already())
    );
}

/// bark asks that before it says that nothing wakes a session.
#[test]
fn wake_says_only_whether_it_is_turned_off() {
    let home = Home::new();
    let wake = |code: i32| {
        let mut command = home.program(&home.path("bin/bark-opencode"));
        let ran = run(command.args(["wake", "--ask"]));
        assert_eq!(ran.status.code(), Some(code), "{ran:?}");
    };
    wake(3);
    home.says_yes();
    wake(1);
    home.write("bark.toml", "wake = false\n");
    wake(3);
    home.write("bark.toml", "zebra");
    wake(3);
}
