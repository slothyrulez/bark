//! `bark-hermes setup`, against a home and a `hermes` of its own.

mod place;

use std::fs;
use std::os::unix::fs::{PermissionsExt as _, symlink};

use bark_testkit::process::run;
use place::{ABOUT, Home, code, failed, said};
use serde_json::{Value, json};

const LATER: &str = "A Hermes that runs has it once it is started again.\n";
const NOW: &str = "bark is in Hermes now. A Hermes that runs has it once it is started again.\n";
const ALREADY: &str = "bark is already in Hermes.\n";
const NOT: &str = "bark is not in Hermes.\n";
const GONE: &str =
    "bark is no longer in Hermes. One that runs may keep it until it is started again.\n";
const AFTER: &str = "A session that is open now is woken once its next turn has ended.\n";
const NO_HERMES: &str = "bark finds no Hermes: `hermes` is not on the PATH.";
const LINES: &str = "config set plugins.entries.bark.allow_gateway_injection true";
const ENABLE: &str = "plugins enable bark";
const REMOVE: &str = "mcp remove bark";

impl Home {
    #[track_caller]
    fn works(&self, args: &[&str]) -> String {
        said(self.command(&["setup"]).args(args))
    }

    #[track_caller]
    fn fails(&self, args: &[&str]) -> String {
        failed(&run(self.command(&["setup"]).args(args)))
    }

    /// It ends with this number, says this, and changes nothing.
    #[track_caller]
    fn ends(&self, args: &[&str], code: i32, says: &str) {
        let before = self.all();
        let ran = run(self.command(&["setup"]).args(args));
        let is_well = ran.status.code() == Some(code) && ran.stderr.is_empty();
        assert!(is_well, "{ran:?}");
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

    fn is_in(&self) {
        let own = code(&self.text("bin/bark"));
        assert_eq!(self.read(".hermes/plugins/bark/__init__.py"), Some(own));
        let about = self.read(".hermes/plugins/bark/plugin.yaml");
        assert_eq!(about.as_deref(), Some(ABOUT));
        let settings = self.settings();
        let disabled = settings["plugins"]["disabled"].as_array().unwrap();
        assert!(!disabled.contains(&"bark".into()));
        let enabled = settings["plugins"]["enabled"].as_array().unwrap();
        assert!(enabled.contains(&"bark".into()));
        assert_eq!(settings["mcp_servers"].get("bark"), None);
    }

    /// What the switch says, without the lines for its reader.
    fn turned(&self) -> Option<String> {
        let text = self.read(".hermes/bark.toml")?;
        let says: Vec<_> = text.lines().filter(|it| !it.starts_with('#')).collect();
        Some(says.join("\n"))
    }

    fn will_wake(&self) -> String {
        format!(
            "bark will then wake an idle session of Hermes when mail comes for it. Each time is a turn on your account. \
            `bark-hermes setup --write --no-wake` turns that off, now or later, in {}.\n",
            self.of("bark.toml")
        )
    }

    fn wakes(&self) -> String {
        format!(
            "bark wakes an idle session of Hermes when mail comes for it. Each time is a turn on your account. \
            `bark-hermes setup --write --no-wake` turns that off, in {}.\n",
            self.of("bark.toml")
        )
    }

    fn sleeps(&self) -> String {
        format!(
            "bark does not wake a session of Hermes: it hears of its mail at your next prompt. `bark-hermes setup --write \
            --wake` turns that on, in {}.\n",
            self.of("bark.toml")
        )
    }

    fn already(&self) -> String {
        format!("{ALREADY}{}", self.wakes())
    }

    /// Only Hermes changes its settings, and it has no command for that alone.
    fn still_named(&self) -> String {
        format!(
            "`plugins.enabled` in {} still names `bark`. Hermes passes over a name without a plugin.\n",
            self.of("config.yaml")
        )
    }

    fn is_off(&self) -> String {
        format!("Waking is off: {} is deleted.\n", self.of("bark.toml"))
    }
}

/// What somebody has there who added bark by hand, with a rule for one of its tools and things of their own.
fn by_hand(bark: &str) -> Value {
    json!({
        "model": {"default": "one"},
        "mcp_servers": {"bark": {"command": bark, "args": ["mcp"]}, "other": {"command": "/x/other"}},
        "approvals": {"tools": {"mcp__bark__send": "ask", "mcp__bark__rename": "deny"}},
        "plugins": {"enabled": ["notes"], "disabled": ["more"]},
    })
}

#[test]
fn without_an_option_it_shows_what_it_would_do_and_changes_nothing() {
    let home = Home::new();
    let expected = format!(
        "bark needs a plugin in Hermes. Nothing has changed yet.\n\n\
        It is two files in {}:\n\n\
        - `__init__.py` gives each session the tools of bark, and starts a turn when mail comes\n\
        - `plugin.yaml` tells Hermes what that is\n\n\
        `bark-hermes setup --files` shows them whole.\n\n\
        Hermes then changes its settings with commands of its own, in {}:\n\n\
        - `hermes {LINES}` lets bark's plugin give Hermes a line, which starts a turn\n\
        - `hermes {ENABLE}` has Hermes load the plugin\n\n{}",
        home.of("plugins/bark"),
        home.of("config.yaml"),
        home.will_wake()
    );
    home.ends(&[], 0, &expected);
    let whole = format!(
        "{}:\n\n{}\n{}:\n\n{ABOUT}",
        home.of("plugins/bark/__init__.py"),
        code(&home.text("bin/bark")),
        home.of("plugins/bark/plugin.yaml"),
    );
    home.ends(&["--files"], 0, &whole);
    assert_eq!(home.changes(), [""; 0]);
}

#[test]
fn it_puts_bark_in_and_takes_it_out_again() {
    let home = Home::new();
    assert_eq!(home.works(&["--write"]), format!("{NOW}{}", home.wakes()));
    home.is_in();
    for name in ["__init__.py", "plugin.yaml"] {
        let file = home.path(".hermes/plugins/bark").join(name);
        let mode = fs::metadata(file).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }
    assert_eq!(home.changes(), [LINES, ENABLE]);
    assert_eq!(home.turned().unwrap(), "wake = true");
    // Each from a folder that is no project, and for the folder in which it looked itself.
    let start = format!("/ {}: ", home.text(".hermes"));
    let calls = home.read("calls").unwrap();
    assert!(calls.lines().all(|it| it.starts_with(&start)), "{calls}");

    home.ends(&[], 3, &home.already());
    home.ends(&["--write"], 0, &home.already());
    // Python keeps its own beside it.
    home.write(
        ".hermes/plugins/bark/__pycache__/__init__.cpython-314.pyc",
        "",
    );
    let gone = format!("{GONE}{}", home.is_off());
    assert_eq!(home.works(&["--remove"]), gone);
    assert!(!home.path(".hermes/plugins/bark").exists());
    let plugins = home.settings()["plugins"].clone();
    assert_eq!(
        (&plugins["enabled"], &plugins["entries"]),
        (&json!([]), &json!({}))
    );
    home.ends(&["--remove"], 0, NOT);
    assert_eq!(home.changes(), [LINES, ENABLE, "plugins remove bark"]);
}

/// Whoever has Hermes ask before a tool of bark, or deny it, has said so by its name. That name stays, and so does what they said.
#[test]
fn the_server_goes_and_the_rules_for_its_tools_stay() {
    let home = Home::new();
    let bark = home.text("bin/bark");
    let had = by_hand(&bark);
    home.sets(&had);
    let plan = home.works(&[]);
    let goes = format!(
        "- `hermes {REMOVE}` takes out the server `bark`. With it, each session would see two barks\n"
    );
    assert!(plan.contains(&goes), "{plan}");
    let gone = format!(
        "{NOW}The server `bark` is gone from {}: the plugin does its work.\n{}",
        home.of("config.yaml"),
        home.wakes()
    );
    assert_eq!(home.works(&["--write"]), gone);
    home.is_in();
    // In this order: there is no moment without a bark.
    assert_eq!(home.changes(), [LINES, ENABLE, REMOVE]);
    let mut has = home.settings();
    assert_eq!(has["approvals"], had["approvals"]);
    assert_eq!(
        has["mcp_servers"],
        json!({"other": {"command": "/x/other"}})
    );
    assert_eq!(has["model"], had["model"]);
    home.works(&["--remove"]);
    has = home.settings();
    assert_eq!(has["approvals"], had["approvals"]);
    assert_eq!(has["plugins"]["enabled"], json!(["notes"]));
    assert_eq!(has["plugins"]["disabled"], json!(["more"]));
}

#[test]
fn it_says_when_the_server_starts_another_bark() {
    let home = Home::new();
    home.sets(&by_hand("/elsewhere/bark"));
    let plan = home.works(&[]);
    let goes = "takes out the server `bark`, which starts another bark. With it,";
    assert!(plan.contains(goes), "{plan}");
    let wrote = home.works(&["--write"]);
    let gone = "The server `bark`, which started another bark, is gone from ";
    assert!(wrote.contains(gone), "{wrote}");
}

/// What somebody set for the server would be gone with it, and the plugin does not have it.
#[test]
fn a_server_with_more_than_bark_wrote_is_left_alone() {
    let home = Home::new();
    let file = home.of("config.yaml");
    let rules = "say under `approvals.tools` there which of bark's tools Hermes shall ask about or deny, such as \
        `mcp__bark__send: ask`. That holds for the plugin too. Then `bark setup hermes --remove` takes it out, and then run \
        this again";
    let takes = "`bark setup hermes --remove` takes it out, and then run this again";
    for (more, named, then) in [
        (json!({"trust": "untrusted"}), "`trust`", rules),
        (json!({"tools": {"exclude": ["send"]}}), "`tools`", rules),
        (
            json!({"env": {"A": "zebra"}, "enabled": true}),
            "`env`",
            takes,
        ),
    ] {
        let mut settings = by_hand(&home.text("bin/bark"));
        let entry = settings["mcp_servers"]["bark"].as_object_mut().unwrap();
        entry.extend(more.as_object().unwrap().clone());
        home.sets(&settings);
        home.refuses(&format!(
            "the server `bark` in {file} has {named}, which bark's plugin would not keep, so nothing changed: {then}"
        ));
        let gone = format!(
            "{GONE}The server `bark` is gone from {file}. It had {named}, which bark does not write.\n"
        );
        assert_eq!(home.works(&["--remove"]), gone);
        assert_eq!(home.settings()["approvals"], settings["approvals"]);
    }
}

#[test]
fn a_server_that_is_not_barks_stays() {
    let home = Home::new();
    let file = home.of("config.yaml");
    for entry in [
        json!({"command": "/x/other", "args": ["mcp"]}),
        json!({"command": home.text("bin/bark"), "args": ["node"]}),
        json!({"url": "https://zebra"}),
        Value::Null,
    ] {
        home.sets(&json!({"mcp_servers": {"bark": entry}}));
        home.refuses(&format!(
            "the server `bark` in {file} is not bark's, so nothing changed: give it another name there or take it out by \
            hand, and then run this again"
        ));
        let stays = format!(
            "{NOT}The server `bark` in {file} is not bark's and stays: take it out by hand if it shall go.\n"
        );
        home.ends(&["--remove"], 0, &stays);
    }
}

#[test]
fn a_bark_that_somebody_turned_off_stays_off() {
    let home = Home::new();
    let file = home.of("config.yaml");
    let plugin = format!(
        "bark's plugin is turned off in Hermes: `plugins.disabled` in {file} names it. `hermes plugins enable bark` turns it \
        on.\n{}",
        home.sleeps()
    );
    home.sets(&json!({"plugins": {"disabled": ["bark"]}}));
    home.ends(&[], 3, &plugin);
    home.ends(&["--write"], 0, &plugin);

    let mut settings = by_hand(&home.text("bin/bark"));
    settings["mcp_servers"]["bark"]["enabled"] = false.into();
    home.sets(&settings);
    let server = format!(
        "bark is turned off in Hermes: so is the server `bark` in {file}. `bark setup hermes --remove` takes that server \
        out.\n"
    );
    home.ends(&["--write"], 0, &format!("{server}{}", home.sleeps()));
    let wakes = home.works(&["--write", "--wake"]);
    let nobody = format!(
        "Waking is turned on, in {}. bark is turned off in Hermes, so no session is woken.\n",
        home.of("bark.toml")
    );
    assert_eq!(wakes, format!("{server}{nobody}"));
    assert_eq!(home.settings(), settings);
}

/// Hermes takes lines of a plugin only when its user says so. A no there is one, and without waking bark asks for no such right.
#[test]
fn it_asks_for_the_right_to_give_lines_only_where_it_wakes() {
    let home = Home::new();
    home.works(&["--write", "--no-wake"]);
    assert_eq!(home.works(&["--write"]), format!("{NOW}{}", home.sleeps()));
    assert_eq!(home.changes(), [ENABLE]);
    home.ends(&[], 3, &format!("{ALREADY}{}", home.sleeps()));
    let wakes = format!("{ALREADY}{}{LATER}", home.wakes());
    assert_eq!(home.works(&["--write", "--wake"]), wakes);
    assert_eq!(home.changes(), [ENABLE, LINES]);
    home.ends(&[], 3, &home.already());

    let mut settings = home.settings();
    settings["plugins"]["entries"]["bark"]["allow_gateway_injection"] = false.into();
    home.sets(&settings);
    let takes_none = format!(
        "{ALREADY}bark does not wake a session of Hermes: `plugins.entries.bark.allow_gateway_injection` in {} is `false`, so \
        Hermes takes no line from bark. `bark-hermes setup --write --wake` turns that on.\n",
        home.of("config.yaml")
    );
    home.ends(&[], 3, &takes_none);
    home.ends(&["--write"], 0, &takes_none);
    fs::remove_file(home.path(".hermes/bark.toml")).unwrap();
    home.ends(&["--write"], 0, &takes_none);
    assert_eq!(home.works(&["--write", "--wake"]), wakes);
    home.ends(&[], 3, &home.already());
}

#[test]
fn it_says_what_is_missing_when_the_plugin_is_there() {
    let home = Home::new();
    home.works(&["--write"]);
    let after = format!("{}{AFTER}", home.already());
    assert_eq!(home.works(&["--write", "--wake"]), after);

    // Nobody has said yes or no.
    fs::remove_file(home.path(".hermes/bark.toml")).unwrap();
    let unsaid = "bark is in Hermes, and nobody has said yet whether it may wake a session. Nothing has changed yet.\n\n";
    home.ends(&[], 0, &format!("{unsaid}{}", home.will_wake()));
    assert_eq!(home.works(&["--write"]), after);

    // The settings have lost it.
    let mut settings = home.settings();
    settings["plugins"]["entries"] = json!({});
    home.sets(&settings);
    let shown = home.works(&[]);
    let takes_none = "bark is in Hermes, but Hermes takes no line from it, so no session is woken. Nothing has changed yet.\n";
    assert!(shown.starts_with(takes_none), "{shown}");
    assert!(
        shown.contains(&format!("\n- `hermes {LINES}` lets ")),
        "{shown}"
    );
    settings["plugins"]["enabled"] = json!([]);
    home.sets(&settings);
    let there = format!(
        "bark needs a change in Hermes. Nothing has changed yet.\n\nThe files of the plugin are there already, in {}.\n",
        home.of("plugins/bark")
    );
    let shown = home.works(&[]);
    assert!(shown.starts_with(&there), "{shown}");
    home.works(&["--write"]);
    home.is_in();
}

#[test]
fn files_of_another_bark_or_with_an_older_text_are_replaced() {
    let home = Home::new();
    home.put("/elsewhere/bark");
    let shown = home.works(&[]);
    let takes = "- `__init__.py` gives each session the tools of bark, and starts a turn when mail comes. It would take the \
        place of the one of bark that is there now, which starts another bark\n- `plugin.yaml` tells Hermes what that is. It \
        is there already\n";
    assert!(shown.contains(takes), "{shown}");
    let wrote = home.works(&["--write"]);
    let took = format!("{NOW}It took the place of a file of bark that started another bark.\n");
    assert!(wrote.starts_with(&took), "{wrote}");
    home.is_in();
}

#[test]
fn what_somebody_else_has_in_that_folder_stays() {
    let home = Home::new();
    let file = home.of("plugins/bark/__init__.py");
    let changed = format!("{}# mine\n", code(&home.text("bin/bark")));
    home.write(".hermes/plugins/bark/__init__.py", &changed);
    home.refuses(&format!(
        "{file} is not as bark writes it, so nothing changed: move it out of that folder, and then run this again"
    ));
    let stays = format!(
        "{NOT}{file} is not as bark writes it and stays: take it out by hand if it shall go.\n"
    );
    home.ends(&["--remove"], 0, &stays);

    // Also once Hermes knows it: its command would delete that file.
    let home = Home::new();
    home.works(&["--write"]);
    home.write(".hermes/plugins/bark/__init__.py", &changed);
    let out = home.works(&["--remove"]);
    let file = home.of("plugins/bark/__init__.py");
    assert!(
        out.contains(&format!("{file} is not as bark writes it and stays")),
        "{out}"
    );
    let named = format!(
        "`plugins.enabled` in {} still names `bark`.\n",
        home.of("config.yaml")
    );
    assert!(out.contains(&named), "{out}");
    let left = home.read(".hermes/plugins/bark/__init__.py");
    assert_eq!(left, Some(changed));
    assert_eq!(home.changes(), [LINES, ENABLE]);

    // Hermes would delete the folder with everything in it.
    for more in ["notes.txt", "__pycache__/mine.pyc"] {
        let home = Home::new();
        home.works(&["--write"]);
        let mine = format!(".hermes/plugins/bark/{more}");
        home.write(&mine, "mine");
        assert_eq!(
            home.works(&["--remove"]),
            format!("{GONE}{}{}", home.is_off(), home.still_named())
        );
        assert_eq!(home.read(&mine).as_deref(), Some("mine"));
        assert!(!home.path(".hermes/plugins/bark/__init__.py").exists());
        // But not the right that bark had there.
        let unset = "config unset plugins.entries.bark";
        assert_eq!(home.changes(), [LINES, ENABLE, unset]);
    }
}

#[test]
fn a_link_goes_and_what_it_leads_to_stays() {
    let home = Home::new();
    home.write("mine/__init__.py", &code("/elsewhere/bark"));
    fs::create_dir_all(home.path(".hermes/plugins/bark")).unwrap();
    let link = home.path(".hermes/plugins/bark/__init__.py");
    symlink(home.path("mine/__init__.py"), &link).unwrap();
    let file = home.of("plugins/bark/__init__.py");
    home.refuses(&format!(
        "{file} is a link, so nothing changed: take it away, and then run this again"
    ));
    let was = format!("{GONE}{file} was a link. The file that it led to is still there.\n");
    assert_eq!(home.works(&["--remove"]), was);
    assert!(home.path("mine/__init__.py").exists() && !link.is_symlink());
}

/// Its command ends well when it did nothing. bark takes out its files itself then.
#[test]
fn it_says_that_the_settings_name_bark_also_when_hermes_did_nothing() {
    let home = Home::new();
    home.works(&["--write"]);
    home.write("odd", "plugins remove bark");
    assert_eq!(
        home.works(&["--remove"]),
        format!("{GONE}{}{}", home.is_off(), home.still_named())
    );
    assert!(!home.path(".hermes/plugins/bark").exists());
}

/// Hermes says that there is no such entry then, though there is one.
#[test]
fn settings_that_hermes_cannot_read_stop_it() {
    let home = Home::new();
    home.write(".hermes/config.yaml", "{\"mcp_servers\": {\"bark\"");
    let said = "Hermes said:\n    Your settings file has a formatting error at line 2.\n    Cannot inspect it: config.yaml is not \
        valid YAML";
    home.refuses(&format!(
        "`hermes config check` failed, so nothing changed. {said}"
    ));
    // What bark can take out by itself goes all the same.
    home.put(&home.text("bin/bark"));
    let why = home.fails(&["--remove"]);
    let cannot = format!(
        "bark: `hermes config check` failed, so bark cannot tell whether {} has a server `bark`. The plugin is out. {said}\n",
        home.of("config.yaml")
    );
    assert_eq!(why, cannot);
    assert!(!home.path(".hermes/plugins/bark").exists());
    assert_eq!(home.changes(), [""; 0]);
}

/// Its commands also end well when they did nothing.
#[test]
fn it_looks_whether_hermes_did_what_it_was_asked() {
    for asked in [LINES, ENABLE, REMOVE] {
        let home = Home::new();
        home.sets(&by_hand(&home.text("bin/bark")));
        home.write("odd", asked);
        let file = home.of("config.yaml");
        let expected = format!(
            "bark: `hermes {asked}` did not fail, but {file} is as before. Only a part of bark is in Hermes: run `bark setup \
            hermes --write` again\n"
        );
        assert_eq!(home.fails(&["--write"]), expected);
        assert_eq!(home.turned(), None, "it wakes nobody yet");
        // Before the plugin is in, the server is what gives a session its bark.
        assert!(home.settings()["mcp_servers"]["bark"].is_object());
        if asked == REMOVE {
            let why = home.fails(&["--remove"]);
            let still = format!(
                "the server `bark` is still in {file}, though `hermes {asked}` did not fail. The plugin is out\n"
            );
            assert!(why.ends_with(&still), "{why}");
        }
        fs::remove_file(home.path("odd")).unwrap();
        home.works(&["--write"]);
        home.is_in();
    }
}

/// Without an answer nobody knows whether there is a server, and with it each session would see two barks.
#[test]
fn a_question_that_fails_is_no_no() {
    let home = Home::new();
    home.sets(&by_hand(&home.text("bin/bark")));
    let asked = "config get mcp_servers.bark --json";
    home.write("fails", asked);
    home.refuses(&format!(
        "`hermes {asked}` failed, so nothing changed. Hermes said:\n    something is wrong\n    and more"
    ));
}

/// What cannot be done in the end is refused before the first change.
#[test]
fn where_waking_cannot_be_turned_on_nothing_changes() {
    let home = Home::new();
    home.write("mine.toml", "wake = false\n");
    symlink(home.path("mine.toml"), home.path(".hermes/bark.toml")).unwrap();
    let before = home.all();
    let why = home.fails(&["--write", "--wake"]);
    let file = home.of("bark.toml");
    assert!(
        why.starts_with(&format!("bark: {file} is a link"))
            && why.ends_with(", so nothing changed\n"),
        "{why}"
    );
    assert_eq!(home.all(), before);
    assert_eq!(home.changes(), [""; 0]);
}

#[test]
fn a_command_that_fails_is_named_with_what_hermes_said() {
    let home = Home::new();
    home.write("fails", ENABLE);
    let expected = format!(
        "bark: `hermes {ENABLE}` failed. Only a part of bark is in Hermes: run `bark setup hermes --write` again. Hermes said:\n    \
        something is wrong\n    and more\n"
    );
    assert_eq!(home.fails(&["--write"]), expected);
    assert_eq!(home.turned(), None);
}

/// A profile has a folder of its own, and `hermes` follows the one that is chosen.
#[test]
fn it_goes_where_this_hermes_keeps_its_settings() {
    let home = Home::new();
    let profile = home.path(".hermes/profiles/work");
    fs::create_dir_all(&profile).unwrap();
    home.write(".hermes/active_profile", "\u{feff}work\n");
    home.works(&["--write"]);
    for name in ["plugins/bark/__init__.py", "config.yaml", "bark.toml"] {
        assert!(profile.join(name).exists(), "{name}");
        assert!(!home.path(".hermes").join(name).exists(), "{name}");
    }
    home.write(".hermes/active_profile", "default");
    home.works(&["--write"]);
    home.is_in();

    // The second one is a folder that is there, but no name.
    for name in ["gone", "../profiles/work"] {
        home.write(".hermes/active_profile", name);
        home.refuses(&format!(
            "{} names a profile that is not there, so nothing changed: `hermes profile use default` goes back to the usual one",
            home.of("active_profile")
        ));
    }
    // Whoever names the folder of a profile means that one.
    let mut named = home.command(&["setup"]);
    let ran = run(named.env("HERMES_HOME", &profile));
    assert_eq!(ran.status.code(), Some(3), "{ran:?}");
    let ran = run(home.command(&["setup"]).env("HERMES_HOME", "own"));
    assert_eq!(
        failed(&ran),
        "bark: HERMES_HOME is not a full path, so nothing changed\n"
    );

    // Hermes has other ways to say it.
    fs::remove_file(home.path(".hermes/active_profile")).unwrap();
    symlink(home.path("other/its.yaml"), home.path("elsewhere")).unwrap();
    home.write("other/its.yaml", "{}");
    home.refuses(&format!(
        "Hermes keeps its settings in another file than {}, and bark does not know that way, so nothing changed",
        home.of("config.yaml")
    ));
}

/// A session belongs to the folder in which its plugin lies, whichever profile is chosen by now. bark's plugin names it.
#[test]
fn a_session_is_woken_by_what_was_said_for_its_own_hermes() {
    let home = Home::new();
    fs::create_dir_all(home.path(".hermes/profiles/work")).unwrap();
    home.works(&["--write"]);
    home.write(".hermes/active_profile", "work");
    let asks = |folder: &str| {
        let mut wake = home.command(&["wake", "--ask"]);
        run(wake.env("HERMES_HOME", home.path(folder)))
            .status
            .code()
    };
    assert_eq!(
        (asks(".hermes"), asks(".hermes/profiles/work")),
        (Some(1), Some(3))
    );
    // One that no window shows is never woken.
    let mut wake = home.command(&["wake", "--ask"]);
    wake.env("HERMES_HOME", home.path(".hermes"))
        .env("BARK_WAKES", "false");
    assert_eq!(run(&mut wake).status.code(), Some(3));
}

#[test]
fn it_needs_hermes_1() {
    let home = Home::new();
    home.write("version", "Hermes Agent v0.23.6 (2026.7.1) · stable");
    home.refuses(
        "bark's plugin needs Hermes 1.0 or newer, and this is 0.23.6, so nothing changed: update Hermes, and then run this again",
    );
    home.write("version", "zebra 1.0.8");
    home.refuses("`hermes --version` names no version, so nothing changed");
}

#[test]
fn without_hermes_only_what_is_barks_own_goes() {
    let home = Home::new();
    home.without_hermes();
    home.ends(&[], 4, &format!("{NO_HERMES}\n"));
    assert_eq!(
        home.fails(&["--write"]),
        "bark: `hermes` is not on the PATH, so nothing changed. Is Hermes installed?\n"
    );
    home.ends(
        &["--remove"],
        4,
        &format!("{NO_HERMES} Nothing of bark is in its folder.\n"),
    );
    home.put(&home.text("bin/bark"));
    home.sets(&by_hand(&home.text("bin/bark")));
    let still = format!(
        "{GONE}{} still names bark, and only Hermes changes that file. Take it out by hand if it shall go.\n",
        home.of("config.yaml")
    );
    assert_eq!(home.works(&["--remove"]), still);
    assert!(!home.path(".hermes/plugins/bark").exists());
}

#[test]
fn it_turns_waking_off_and_that_stays() {
    let home = Home::new();
    home.works(&["--write"]);
    let mut turns = home.command(&["setup", "--write", "--no-wake"]);
    home.without_hermes();
    assert_eq!(said(&mut turns), home.sleeps());
    assert_eq!(home.turned().unwrap(), "wake = false");
    let out = home.works(&["--remove"]);
    assert!(out.contains("Your no to waking stays in "), "{out}");
    assert_eq!(home.turned().unwrap(), "wake = false");
}
