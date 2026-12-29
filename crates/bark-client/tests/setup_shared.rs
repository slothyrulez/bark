//! What the setups of the extensions have in common.

use std::fs;
use std::os::unix::fs::{PermissionsExt as _, symlink};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::time::Duration;

use bark_client::own::{Texts, not_written};
use bark_client::setup::{Asks, Change, Removal, can_write, full, is_bark, other_bark, read};
use bark_client::switch::{Agent, Switch};
use bark_client::{Unanswered, WAKE_OFF, is_version, shown, version_of};

#[test]
fn the_options_say_what_is_asked_for() {
    assert_eq!(Change::of(false, false, false), Change::Show);
    assert_eq!(
        Change::of(true, false, false),
        Change::Write { wake: false }
    );
    assert_eq!(Change::of(true, false, true), Change::Write { wake: true });
    assert_eq!(Change::of(false, true, false), Change::Remove);
}

#[test]
fn bark_is_known_by_the_name_of_the_program_alone() {
    for is in ["bark", "/opt/bark", "/somewhere else/bark"] {
        assert!(is_bark(is), "{is}");
    }
    for is_not in ["", "/", "/opt/bark-pi", "/bark/other", "bark.old", "Bark"] {
        assert!(!is_bark(is_not), "{is_not}");
    }
}

#[test]
fn only_a_full_path_names_a_folder() {
    assert_eq!(full("HOME", "/home/me"), Ok(PathBuf::from("/home/me")));
    for path in ["", "me", "./me", "~/me"] {
        let why = "HOME is not a full path, so nothing changed";
        assert_eq!(full("HOME", path), Err(why.into()), "{path}");
    }
}

#[test]
fn a_file_of_somebody_else_stays_and_is_said() {
    let blocker = not_written(Path::new("/pi/bark.js"));
    assert_eq!(
        blocker.refusal(),
        "/pi/bark.js is not as bark writes it, so nothing changed: move it out of that folder, and then run this again"
    );
    assert_eq!(
        blocker.stays(),
        "/pi/bark.js is not as bark writes it and stays: take it out by hand if it shall go.\n"
    );
}

/// `bark report` prints these words, so they are the same for each agent program.
#[test]
fn a_report_says_how_a_file_of_barks_stands() {
    const TEXTS: Texts = Texts(&["now(\"/the/path/of/bark\")", "older(\"/the/path/of/bark\")"]);
    const ABOUT: Texts = Texts(&["about", "was about"]);
    let folder = tempfile::tempdir().unwrap();
    let (bark, link) = (folder.path().join("bark"), folder.path().join("by/bark"));
    fs::write(&bark, "").unwrap();
    fs::create_dir(folder.path().join("by")).unwrap();
    symlink(&bark, &link).unwrap();
    let file = folder.path().join("file");
    let asks = Asks::of(Some(&bark));
    let stands = |texts: &Texts, holds: &str| {
        fs::write(&file, holds).unwrap();
        asks.stands(texts.lies(&file), ", turned off")
    };
    let [own, linked] = [&bark, &link].map(|path| path.to_str().unwrap());
    for (texts, holds, says) in [
        (&TEXTS, TEXTS.render(own), "starts this bark, turned off"),
        (
            &TEXTS,
            TEXTS.render(linked),
            "starts this bark, by another path, turned off",
        ),
        (
            &TEXTS,
            TEXTS.render("/other/bark"),
            "starts another bark than this one, turned off",
        ),
        (
            &TEXTS,
            TEXTS.render(own).replace("now", "older"),
            "starts this bark, with an older text, turned off",
        ),
        (&TEXTS, "mine".into(), "another file has the name"),
        (&ABOUT, "about".into(), "is there, turned off"),
        (
            &ABOUT,
            "was about".into(),
            "is there, with an older text, turned off",
        ),
    ] {
        assert_eq!(stands(texts, &holds), says, "{holds}");
    }
    fs::remove_file(&file).unwrap();
    assert_eq!(asks.stands(TEXTS.lies(&file), ""), "missing");
    assert_eq!(asks.stands(Err(String::new().into()), ""), "cannot be read");
}

#[test]
fn a_report_says_why_an_agent_program_names_no_version() {
    assert_eq!(Unanswered::Missing.word(), "does not start");
    assert_eq!(Unanswered::Unstarted.word(), "does not start");
    assert_eq!(Unanswered::Silent.word(), "does not answer");
}

/// bark takes only this one number for "turned off". Anything else is a no.
#[test]
fn where_something_else_wakes_bark_only_hears_whether_that_is_turned_off() {
    let folder = tempfile::tempdir().unwrap();
    let agent = Agent {
        name: "Some",
        word: "some",
        session: "session of Some",
        hears_at_prompts: false,
    };
    let switch = Switch::of(agent, folder.path());
    let ends = || {
        switch
            .wakes_elsewhere("the plugin does")
            .map_err(|why| why.to_string())
    };
    let off: ExitCode = WAKE_OFF.into();
    assert_eq!(ends(), Ok(off));
    switch.turn(true).unwrap();
    assert_eq!(ends(), Err("the plugin does".into()));
    switch.turn(false).unwrap();
    assert_eq!(ends(), Ok(off));
}

#[test]
fn a_setup_says_which_other_bark_an_entry_starts() {
    let of = |path| other_bark(path, "/a/bark");
    assert_eq!(of("/a/bark"), None);
    let other = ("starts another bark", "started another bark");
    assert_eq!(of("/b/bark"), Some(other));
    let odd = (
        "starts a bark without a full path",
        "started a bark without a full path",
    );
    assert_eq!(of("bark"), Some(odd));
}

/// Each part goes on its own, and an error also says what is out and what was said.
#[test]
fn what_is_taken_out_and_what_is_left_is_said_together() {
    const TEXTS: Texts = Texts(&["own"]);
    let folder = tempfile::tempdir().unwrap();
    let agent = Agent {
        name: "Some",
        word: "some",
        session: "session of Some",
        hears_at_prompts: false,
    };
    let switch = Switch::of(agent, folder.path());
    let at = |name: &str| folder.path().join(name);
    for (name, holds) in [("own", "own"), ("led-to", "own"), ("theirs", "mine")] {
        fs::write(at(name), holds).unwrap();
    }
    symlink(at("led-to"), at("link")).unwrap();

    let mut its = Removal::of(&switch);
    assert!(!its.has_changed && its.said.is_empty() && its.no.is_empty());
    assert!(!its.take(&TEXTS, &at("missing")));
    assert_eq!(its.failed(), None);
    its.left.push("that stays".into());
    assert_eq!(its.failed().unwrap(), "that stays. Nothing changed");
    its.has_changed = true;
    assert_eq!(its.failed().unwrap(), "that stays");

    assert!(its.take(&TEXTS, &at("own")) && its.take(&TEXTS, &at("link")));
    assert!(!its.take(&TEXTS, &at("theirs")));
    assert!(!at("own").exists() && !at("link").is_symlink());
    assert!(at("led-to").exists() && at("theirs").exists());
    its.out.push("The file is out");
    let [link, theirs] = [at("link"), at("theirs")].map(|path| shown::path(&path));
    assert_eq!(
        its.failed().unwrap(),
        format!(
            "that stays. The file is out. {link} was a link. The file that it led to is still there. {theirs} is not as \
            bark writes it and stays: take it out by hand if it shall go."
        )
    );
}

/// A no from before the change stays, and the plan says so.
#[test]
fn the_plan_says_what_a_yes_means_for_waking() {
    let folder = tempfile::tempdir().unwrap();
    let agent = Agent {
        name: "Some",
        word: "some",
        session: "session of Some",
        hears_at_prompts: false,
    };
    let switch = Switch::of(agent, folder.path());
    assert_eq!(switch.after_a_yes(), switch.will_wake());
    switch.turn(false).unwrap();
    assert_eq!(switch.after_a_yes(), switch.means(&switch.stands()));
    assert_ne!(switch.after_a_yes(), switch.will_wake());
    switch.turn(true).unwrap();
    assert_eq!(switch.after_a_yes(), switch.will_wake());
}

/// With the name of the agent program, and never with what is in the file.
#[test]
fn what_is_the_matter_with_a_file_of_an_agent_program_is_said() {
    let folder = tempfile::tempdir().unwrap();
    let at = |name: &str| folder.path().join(name);
    let of = |name: &str| read(&at(name), 4, "Some").map_err(|why| (why.why, why.too_long));
    let says = |name: &str, what: &str, too_long| {
        let named = shown::path(&at(name));
        assert_eq!(of(name), Err((format!("{named} {what}"), too_long)));
    };
    assert_eq!(of("missing"), Ok(None));
    fs::write(at("fits"), "four").unwrap();
    assert_eq!(of("fits"), Ok(Some(b"four".to_vec())));
    fs::write(at("long"), "fives").unwrap();
    says("long", "is too long for a file of Some", true);
    fs::create_dir(at("folder")).unwrap();
    says("folder", "is not a file", false);
    symlink(at("nowhere"), at("link")).unwrap();
    says("link", "is a link to nothing", false);
    let (why, too_long) = of("fits/below").unwrap_err();
    let named = shown::path(&at("fits/below"));
    assert!(
        why.starts_with(&format!("{named} cannot be read: ")),
        "{why}"
    );
    assert!(!too_long);
}

#[test]
fn a_file_that_its_user_may_not_write_is_in_the_way() {
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("file");
    fs::write(&file, "").unwrap();
    assert!(can_write(&file).is_ok());
    fs::set_permissions(&file, fs::Permissions::from_mode(0o400)).unwrap();
    let why = can_write(&file).unwrap_err().refusal();
    let named = shown::path(&file);
    let says = format!(
        "cannot write {named}, so nothing changed: give yourself the right to write it, and then run this again"
    );
    assert_eq!(why, says);
}

/// A report has one word for each way in which there is no version, and a setup may look at what was printed.
#[test]
fn an_agent_program_says_its_version_or_there_is_a_word_for_why_not() {
    let asks = |script: &str| {
        let mut command = Command::new("/bin/sh");
        command.args(["-c", script]);
        let find = |line: &&str| is_version(line);
        let version = version_of(&mut command, Duration::from_secs(20), 100, |said| {
            said.lines().find(find)
        });
        version.map_err(|why| (why.word, why.said))
    };
    assert_eq!(asks("echo Some; echo 1.2.3"), Ok("1.2.3".into()));
    let none = Err(("says nothing", "Some 1.2.3\n".into()));
    assert_eq!(asks("echo Some 1.2.3"), none);

    let word = |mut command: Command, patience| {
        let version = version_of(&mut command, patience, 100, |_| None);
        version.map_err(|why| (why.word, why.said)).unwrap_err()
    };
    let missing = word(Command::new("/nowhere/some"), Duration::from_secs(20));
    assert_eq!(missing, ("does not start", String::new()));
    let mut slow = Command::new("/bin/sh");
    slow.args(["-c", "echo 1.2.3; exec sleep 60"]);
    let slow = word(slow, Duration::from_millis(50));
    assert_eq!(slow, ("does not answer", String::new()));
}
