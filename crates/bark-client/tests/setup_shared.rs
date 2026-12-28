//! What the setups of the extensions have in common.

use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use bark_client::own::{Texts, not_written};
use bark_client::setup::{Asks, Change, full, is_bark};
use bark_client::switch::{Agent, Switch};
use bark_client::{Unanswered, WAKE_OFF};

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
