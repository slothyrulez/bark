//! `bark-hermes state`, which bark asks for a bug report: the version of Hermes first, then how bark stands there, in sentences
//! of its own.

mod place;

use std::fs;
use std::os::unix::fs::symlink;
use std::time::Instant;

use bark_client::STATE_WITHIN;
use bark_testkit::process::{make_pipe, write_program};
use place::{Home, code, said};

impl Home {
    #[track_caller]
    fn state(&self) -> String {
        said(&mut self.command(&["--bark", &self.text("bin/bark"), "state"]))
    }

    /// How the parts stand, after the version.
    #[track_caller]
    fn stands(&self, code: &str, about: &str, waking: &str) {
        let expected = format!(
            "agent: 1.0.8\nFile of the plugin: {code}\nFile about the plugin: {about}\nSettings: not looked at\nWaking: \
            {waking}\n"
        );
        assert_eq!(self.state(), expected);
    }
}

#[test]
fn without_hermes_it_says_so_and_nothing_else() {
    let home = Home::new();
    home.put(&home.text("bin/bark"));
    home.without_hermes();
    assert_eq!(home.state(), "agent: not found\n");
}

#[test]
fn it_says_the_version_of_hermes_only_if_that_is_one() {
    let home = Home::new();
    for (says, agent) in [
        (
            "Hermes Agent v1.0.8+2146.g73cd2be (2026.9.24) · stable",
            "1.0.8",
        ),
        ("a word before\nHermes Agent v1.2.0 (2026.10.1)", "1.2.0"),
        ("zebra 1.0.8", "says nothing"),
        ("Hermes Agent vzebra", "says nothing"),
        ("", "says nothing"),
    ] {
        home.write("version", says);
        let state = home.state();
        assert_eq!(
            state.lines().next().unwrap(),
            format!("agent: {agent}"),
            "{says}"
        );
    }
}

/// Any other command may first finish an update of Hermes, and a report changes nothing.
#[test]
fn it_asks_hermes_only_for_its_version() {
    let home = Home::new();
    home.state();
    let calls = home.read("calls").unwrap();
    assert_eq!(calls, "/ None: --version\n");
}

#[test]
fn it_does_not_wait_longer_than_bark_does() {
    let home = Home::new();
    write_program(&home.path("bin/hermes"), "#!/bin/sh\nexec sleep 60\n");
    let started = Instant::now();
    let state = home.state();
    assert!(state.starts_with("agent: does not answer\n"), "{state}");
    assert!(started.elapsed() < STATE_WITHIN);
}

#[test]
fn it_says_how_the_two_files_stand() {
    let home = Home::new();
    home.stands("missing", "missing", "off");
    let bark = home.text("bin/bark");
    let link = home.text("bark");
    symlink(&bark, &link).unwrap();
    for (bark, stands) in [
        (&bark, "starts this bark"),
        (&link, "starts this bark, by another path"),
        (
            &"/home/zebra/bark".into(),
            "starts another bark than this one",
        ),
    ] {
        home.put(bark);
        home.stands(stands, "is there", "off");
    }
    home.write(".hermes/plugins/bark/plugin.yaml", "zebra");
    home.write(
        ".hermes/plugins/bark/__init__.py",
        &format!("{}\n", code(&bark)),
    );
    home.stands(
        "another file has the name",
        "another file has the name",
        "off",
    );
    let file = home.path(".hermes/plugins/bark/__init__.py");
    fs::remove_file(&file).unwrap();
    make_pipe(&file);
    home.stands(
        "another file has the name",
        "another file has the name",
        "off",
    );
}

#[test]
fn it_says_whether_bark_wakes_a_session() {
    let home = Home::new();
    for (text, stands) in [
        ("wake = true\n", "on"),
        ("wake = false\n", "off"),
        ("zebra", "not understood"),
    ] {
        home.write(".hermes/bark.toml", text);
        home.stands("missing", "missing", stands);
    }
}

#[test]
fn it_looks_where_hermes_keeps_its_files() {
    let home = Home::new();
    home.write("own/bark.toml", "wake = true\n");
    let own = home.path("own");
    let state = said(home.command(&["state"]).env("HERMES_HOME", own));
    assert!(state.ends_with("\nWaking: on\n"), "{state}");
    let state = said(home.command(&["state"]).env("HERMES_HOME", "own"));
    assert_eq!(state, "agent: 1.0.8\nSettings: not found\n");
}

#[test]
fn without_a_name_for_bark_it_takes_the_one_beside_it() {
    let home = Home::new();
    home.put(&home.text("bin/bark"));
    let state = said(&mut home.command(&["state"]));
    assert!(
        state.contains("\nFile of the plugin: starts this bark\n"),
        "{state}"
    );
}
