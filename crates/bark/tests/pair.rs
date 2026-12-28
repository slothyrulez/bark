//! Two machines pair with the commands that the user types.

mod place;
mod server;

use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::fs::symlink;
use std::path::Path;
use std::process::{Child, ChildStdout, Command, Output, Stdio};

use bark_testkit::network::own_address;
use bark_testkit::process;
use bark_testkit::terminal::Terminal;
use bark_testkit::wait::poll_until;
use place::{BARK, Place};
use rustix::process::{Pid, Signal, kill_process};
use serde_json::json;
use server::Server;

fn command(place: &Place, args: &[&str]) -> Command {
    let mut command = Command::new(BARK);
    command.args(args).envs(place.environment());
    command
}

fn run(place: &Place, args: &[&str]) -> Output {
    process::run(&mut command(place, args))
}

fn works(place: &Place, args: &[&str]) -> String {
    let ran = run(place, args);
    assert!(ran.status.success(), "{args:?}: {ran:?}");
    String::from_utf8(ran.stdout).unwrap()
}

/// `bark join`, which reads this from its input.
fn joins(place: &Place, args: &[&str], input: &[u8]) -> Output {
    let mut command = command(place, args);
    command.stdin(Stdio::piped()).stdout(Stdio::piped());
    let mut child = command.stderr(Stdio::piped()).spawn().unwrap();
    // It may have ended before it read all.
    let _ = child.stdin.take().unwrap().write_all(input);
    process::output(child)
}

fn fails(place: &Place, args: &[&str]) -> String {
    let ran = run(place, args);
    assert_eq!(ran.status.code(), Some(1), "{args:?}: {ran:?}");
    assert!(ran.stdout.is_empty(), "{args:?}: {ran:?}");
    String::from_utf8(ran.stderr).unwrap()
}

/// With an address, so that others can reach it. Its node does not run yet.
fn machine() -> Place {
    let place = Place::new();
    place.folders.prepare().unwrap();
    let config = format!("listen = \"{}\"", own_address());
    fs::write(place.folders.config.join("config.toml"), config).unwrap();
    place
}

struct Invite {
    code: String,
    child: Child,
    says: BufReader<ChildStdout>,
}

impl Drop for Invite {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn invite(place: &Place, label: &str) -> Invite {
    let mut command = command(place, &["invite", label]);
    let mut child = command.stdout(Stdio::piped()).spawn().unwrap();
    let mut says = BufReader::new(child.stdout.take().unwrap());
    let mut said = String::new();
    while !said.contains("Waiting") {
        assert_ne!(says.read_line(&mut said).unwrap(), 0, "it ended: {said}");
    }
    // The form without the code comes first: that one keeps it out of the history of the shell.
    assert!(said.contains("\n\n  bark join NAME\n\n"), "{said}");
    let mut codes = said.lines().map(str::trim);
    let code = codes.find(|line| line.starts_with("bark1_"));
    let code = code.unwrap_or_else(|| panic!("{said}")).into();
    Invite { code, child, says }
}

/// What is in each file there. The folders are for files of messages.
fn files(folder: &Path) -> impl Iterator<Item = Vec<u8>> {
    let all = fs::read_dir(folder).unwrap().map(|it| it.unwrap().path());
    all.filter(|it| !it.is_dir())
        .map(|it| fs::read(it).unwrap())
}

/// All that it wrote, except what the program itself stores under a key.
fn holds(place: &Place, what: &str) -> bool {
    let folders = [&place.folders.config, &place.folders.data];
    let mut files = folders.into_iter().flat_map(|it| files(it));
    files.any(|bytes| bytes.windows(what.len()).any(|it| it == what.as_bytes()))
}

/// Neither what the commands say nor any file beside the keys, such as the log, holds a key.
fn keys_stay_apart(place: &Place) {
    let mut told: Vec<_> = files(&place.folders.data).collect();
    assert!(told.len() >= 2, "the database is there");
    told.extend([["status"], ["peers"], ["log"]].map(|args| works(place, &args).into_bytes()));
    for name in ["store.key", "signing.key", "link.key"] {
        let key = fs::read(place.folders.config.join(name)).unwrap();
        assert_eq!(key.len(), 32, "{name}");
        let hex: String = key.iter().map(|byte| format!("{byte:02x}")).collect();
        let listed = format!("{key:?}");
        for form in [
            &key,
            hex.as_bytes(),
            hex.to_uppercase().as_bytes(),
            listed.as_bytes(),
        ] {
            for bytes in &told {
                assert!(!bytes.windows(form.len()).any(|it| it == form), "{name}");
            }
        }
    }
}

#[test]
fn two_machines_pair_show_it_and_part() {
    let (one, other) = (machine(), machine());
    let mut inviting = invite(&one, "laptop");
    // As it may come from another system, or from somebody who copied more than the code.
    let line = format!("  {}\t\r\n", inviting.code);
    let joined = joins(&other, &["join", "desk"], line.as_bytes());
    assert!(joined.status.success(), "{joined:?}");
    // Nobody is asked where nobody can answer.
    assert_eq!(String::from_utf8(joined.stderr).unwrap(), "");
    let joined = String::from_utf8(joined.stdout).unwrap();
    let mut invited = String::new();
    inviting.says.read_to_string(&mut invited).unwrap();
    assert!(inviting.child.wait().unwrap().success());

    let key = |place| {
        let status = works(place, &["status"]);
        let key = status
            .lines()
            .find_map(|line| line.strip_prefix("Machine: "));
        key.unwrap().to_owned()
    };
    for (said, label, key) in [
        (joined, "desk", key(&one)),
        (invited, "laptop", key(&other)),
    ] {
        assert!(said.contains(&format!("Paired with {label}.")), "{said}");
        assert!(said.contains(&key), "{said}");
    }
    for (place, label, key) in [(&one, "laptop", key(&other)), (&other, "desk", key(&one))] {
        poll_until("they are connected", || {
            works(place, &["peers"]).contains(&format!("  {label}: connected, at 127."))
        });
        let peers = works(place, &["peers"]);
        assert!(peers.contains(&key), "{peers}");
        assert!(!peers.contains(SILENT), "{peers}");
        let status = works(place, &["status"]);
        assert!(status.contains(peers.trim_end()), "{status}");
        assert!(status.contains("Link: open at 127."), "{status}");
        assert!(!holds(place, &inviting.code), "the code is in a file");
        keys_stay_apart(place);
    }

    let (mut api, mut web) = (
        Server::ready(&one, "/src/api"),
        Server::ready(&other, "/src/web"),
    );
    web.name();
    let who = api.works("who", json!({}));
    assert!(
        who.contains("Running, sees a message later: web@laptop."),
        "{who}"
    );
    drop((api, web));

    works(&one, &["unpair", "laptop"]);
    assert_eq!(works(&one, &["peers"]), "Paired machines: none\n");
    poll_until("the other one notices", || {
        works(&other, &["peers"]).contains("desk: not connected")
    });
    // It cannot know why.
    for args in [["peers"], ["status"]] {
        let said = works(&other, &args);
        let after = said.split("desk: not connected").nth(1).unwrap();
        let next = after.lines().nth(1).unwrap_or_default();
        assert_eq!(next, SILENT, "{said}");
    }
    let again = fails(&one, &["unpair", "laptop"]);
    assert!(again.contains("no paired machine has the name laptop"));
}

const SILENT: &str = "  A machine that is not connected may be off or out of reach, or may have ended \
    the pairing on its side: it is silent in both cases.";

/// Without it the next node would not start, because the other machine lets in only the old key.
#[test]
fn restart_notices_that_the_key_of_the_link_is_lost() {
    let (one, other) = (machine(), machine());
    let mut inviting = invite(&one, "laptop");
    works(&other, &["join", &inviting.code, "desk"]);
    assert!(inviting.child.wait().unwrap().success());
    let node = one.the_node();
    let key = one.folders.config.join("link.key");
    let away = one.folders.config.join("away");
    fs::rename(&key, &away).unwrap();
    let said = fails(&one, &["restart"]);
    assert!(said.contains("link.key"), "{said}");
    assert!(said.contains("so nothing changed"), "{said}");
    assert_eq!(one.the_node(), node);
    fs::rename(&away, &key).unwrap();
    works(&one, &["restart"]);
    assert_ne!(one.the_node(), node);
}

/// Ctrl-C.
#[test]
fn a_code_that_was_taken_back_is_worth_nothing() {
    let (one, other) = (machine(), machine());
    let old = invite(&one, "laptop");
    let code = old.code.clone();
    kill_process(Pid::from_child(&old.child), Signal::INT).unwrap();
    drop(old);
    // A new one opens the port again.
    let _new = invite(&one, "laptop");
    let said = fails(&other, &["join", &code, "desk"]);
    assert!(said.contains("wrong, too old, or was used"), "{said}");
    assert_eq!(works(&one, &["peers"]), "Paired machines: none\n");
}

#[test]
fn what_cannot_work_is_said_in_words() {
    let one = Place::new();
    let said = fails(&one, &["invite", "laptop"]);
    assert!(said.contains("listen") && said.contains("config.toml"));
    let said = fails(&one, &["join", "bark-code", "desk"]);
    assert!(said.contains("not a whole code"), "{said}");
    let status = works(&one, &["status"]);
    assert!(status.contains("Link: off"), "{status}");
    assert!(status.contains("Paired machines: none"), "{status}");
    for args in [
        ["invite", "Laptop"].as_slice(),
        &["join", "code", "a b"],
        &["join"],
        &["unpair", ""],
    ] {
        assert!(!run(&one, args).status.success(), "{args:?}");
    }
}

/// Whoever has the code can pair. A terminal keeps what is said, and an agent may read it.
#[test]
fn no_error_of_join_says_the_code() {
    // Shorter than a real one: the node would try for a while to reach the machine in it.
    let code = format!("bark1_{}", "Zebra9_-".repeat(10));
    let line = format!("{code}\n");
    // As it is copied from a narrow terminal. No part of it is longer than a name may be.
    let (start, end) = code.split_at(50);
    let broken = format!("{start}\n{end}");
    let other = machine();
    let cases: &[(&[&str], &str)] = &[
        (&["join", &code], ""),
        (&["join", "desk", &code], ""),
        (&["join", &code, "desk", "more"], ""),
        (&["join", "desk", "more", &code], ""),
        (&["join", &code, "Desk"], ""),
        (&["join", &code, "desk"], ""),
        (&["join", "--", &code, "desk"], ""),
        (&["invite", &code], ""),
        (&["setup", &code], ""),
        (&["test", &code], ""),
        (&["join", &broken], ""),
        (&["join", &broken, "desk", "more"], ""),
        (&["setup", &broken], ""),
        (&["test", &broken], ""),
        (&["test", start, end], ""),
        (&["join", start, end, "desk"], ""),
        (&["join", "desk"], &line),
        (&["join", "Desk"], &line),
        // Neither is one line with a code.
        (&["join", "desk"], ""),
        (&["join", "desk"], "\n"),
    ];
    for (args, input) in cases {
        let ran = joins(&other, args, input.as_bytes());
        assert_eq!(ran.status.code(), Some(1), "{args:?}: {ran:?}");
        let said = [ran.stdout, ran.stderr].concat();
        let said = String::from_utf8(said).unwrap();
        assert!(said.starts_with("bark: "), "{args:?}: {said}");
        assert!(!said.contains("ebra"), "{args:?}: {said}");
    }
    let log = fs::read_to_string(other.folders.log()).unwrap_or_default();
    assert!(!log.contains("ebra"), "{log}");
    let said = String::from_utf8(joins(&other, &["join", &code], b"").stderr).unwrap();
    assert!(said.contains("`bark join NAME`"), "{said}");
    // That is no error.
    let help = works(&other, &["join", &code, "--help"]);
    assert!(help.contains("Usage: bark join [CODE] <LABEL>"), "{help}");
}

/// Such as the marks around a pasted text. `bark setup` shows them escaped, so what it says does not hold the
/// word as it was typed.
#[test]
fn no_error_says_a_code_that_has_invisible_characters() {
    let code = format!("bark1_{}", "Zebra9_-".repeat(11));
    let (start, end) = code.split_at(50);
    let place = Place::new();
    for typed in [
        format!("\u{1b}[200~{code}\u{1b}[201~"),
        format!("{code}\u{7}"),
        format!("\u{200c}{code}"),
        format!("{start}\u{200b}{end}"),
    ] {
        for args in [
            ["setup", &typed].as_slice(),
            &["test", &typed],
            &["join", &typed],
        ] {
            let said = fails(&place, args);
            assert!(!said.contains("ebra"), "{args:?}: {said}");
            assert!(said.contains("does not take a code"), "{args:?}: {said}");
        }
    }
}

/// Its letters are in every error.
#[test]
fn a_short_name_after_a_code_that_is_cut_off_hides_no_error() {
    let cut = format!("bark1_{}", "Zebra9_-".repeat(9));
    let other = machine();
    for name in ["a", "m", "in", "code", "whole"] {
        let said = fails(&other, &["join", &cut, name]);
        assert!(said.contains("not a whole code"), "{name}: {said}");
        assert!(!said.contains("ebra"), "{name}: {said}");
    }
}

/// It has to be there, unlike the code.
#[test]
fn the_help_of_join_says_everywhere_that_the_name_is_needed() {
    for flag in ["-h", "--help"] {
        let help = works(&Place::new(), &["join", flag]);
        assert!(!help.contains("[LABEL]"), "{help}");
        for (word, what) in [
            ("[CODE]", "What `bark invite` shows"),
            ("<LABEL>", "What the other machine is called here"),
        ] {
            let mut lines = help.lines().map(str::trim_start);
            let line = lines.find_map(|line| line.strip_prefix(word)).unwrap();
            assert!(line.trim_start().starts_with(what), "{help}");
        }
        assert!(help.contains("-h, --help"), "{help}");
    }
}

/// Only the length tells them apart.
#[test]
fn a_name_that_starts_like_a_code_is_a_name() {
    let other = machine();
    // This starts the node too, which knows the names.
    let code = invite(&other, "laptop").code.clone();
    assert_eq!(code.len(), 94, "a name can be as long");
    let longest = format!("bark1_{}", "x".repeat(58));
    for name in ["bark1_fix", "my-bark1_fix", &longest] {
        let said = fails(&other, &["test", name]);
        assert!(!said.contains("does not take a code"), "{said}");
        assert!(said.contains(name), "{said}");
        // The node says that of the code, so the name was a name.
        for args in [["join", name].as_slice(), &["join", "bark-code", name]] {
            let said = joins(&other, args, b"bark-code\n");
            let said = String::from_utf8(said.stderr).unwrap();
            assert!(said.contains("not a whole code"), "{args:?}: {said}");
        }
    }
}

/// A folder may be called anything.
#[test]
fn the_path_of_the_program_is_no_code() {
    let place = Place::new();
    let folder = place.folders.data.join(format!("bark1_{}", "x".repeat(90)));
    fs::create_dir_all(&folder).unwrap();
    let bark = folder.join("bark");
    symlink(BARK, &bark).unwrap();
    let mut command = Command::new(bark);
    let ran = process::run(command.arg("nonsense").envs(place.environment()));
    let said = String::from_utf8(ran.stderr).unwrap();
    assert!(said.contains("'nonsense'"), "{said}");
}

/// Such as over ssh without a terminal: nothing would say that it waits.
#[test]
fn join_says_after_a_moment_that_it_reads_the_code_from_the_input() {
    let other = machine();
    let mut command = command(&other, &["join", "desk"]);
    command.stdin(Stdio::piped()).stderr(Stdio::piped());
    let mut child = command.spawn().unwrap();
    let mut input = child.stdin.take().unwrap();
    let mut says = BufReader::new(child.stderr.take().unwrap());
    let mut said = String::new();
    says.read_line(&mut said).unwrap();
    assert_eq!(said, "Reading the code from the input.\n");
    input.write_all(b"bark-code\n").unwrap();
    says.read_to_string(&mut said).unwrap();
    assert!(said.contains("not a whole code"), "{said}");
    assert_eq!(said.matches("Reading").count(), 1, "{said}");
    assert_eq!(child.wait().unwrap().code(), Some(1));
}

/// The two forms, also after the sign that no option follows.
#[test]
fn join_takes_the_code_before_the_name_or_from_its_input() {
    let other = machine();
    for args in [
        ["join", "bark-code", "desk"].as_slice(),
        &["join", "--", "bark-code", "desk"],
        &["join", "desk"],
        &["join", "--", "desk"],
    ] {
        // The node says that of the code. So it was one, and the name was a name.
        let said = joins(&other, args, b"bark-code\n");
        let said = String::from_utf8(said.stderr).unwrap();
        assert!(said.contains("not a whole code"), "{args:?}: {said}");
    }
}

#[test]
fn join_reads_one_line_and_not_without_end() {
    let other = machine();
    // Nobody ends this input.
    let mut command = command(&other, &["join", "desk"]);
    command.stdin(Stdio::piped()).stderr(Stdio::piped());
    let mut child = command.spawn().unwrap();
    let mut input = child.stdin.take().unwrap();
    input.write_all(b"  bark-code \nmore").unwrap();
    let ran = process::output(child);
    let said = String::from_utf8(ran.stderr).unwrap();
    assert!(said.contains("not a whole code"), "{said}");
    drop(input);
    for input in ["x".repeat(1024 * 1024).as_bytes(), b"\xff\xfe\n"] {
        let ran = joins(&other, &["join", "desk"], input);
        assert_eq!(ran.status.code(), Some(1), "{ran:?}");
        assert!(ran.stderr.len() < 300, "{ran:?}");
    }
    let mut endless = self::command(&other, &["join", "desk"]);
    endless.stdin(fs::File::open("/dev/zero").unwrap());
    endless.stdout(Stdio::piped()).stderr(Stdio::piped());
    let ran = process::output(endless.spawn().unwrap());
    assert_eq!(ran.status.code(), Some(1), "{ran:?}");
}

#[test]
fn at_a_terminal_join_asks_for_the_code() {
    let other = machine();
    let terminal = Terminal::new();
    let mut command = command(&other, &["join", "desk"]);
    terminal.gives(&mut command);
    let seen = terminal.run(&mut command, &[("The code: ", "bark-code\n")]);
    assert_eq!(seen.status.code(), Some(1), "{seen:?}");
    assert!(seen.terminal.contains("not a whole code"), "{seen:?}");
    // Nobody answers: what it says then has a line of its own.
    let terminal = Terminal::new();
    let mut command = self::command(&other, &["join", "desk"]);
    terminal.gives(&mut command);
    let seen = terminal.run(&mut command, &[("The code: ", "\u{4}")]);
    assert!(
        seen.terminal.contains("\nbark: there was no code"),
        "{seen:?}"
    );
    // Its input is not the terminal: whoever sits there hears what it waits for.
    let terminal = Terminal::new();
    let mut command = self::command(&other, &["join", "desk"]);
    command.stdin(fs::File::open("/dev/null").unwrap());
    command.stdout(Stdio::piped()).stderr(terminal.end());
    let seen = terminal.run(&mut command, &[]);
    let says = "Reading the code from the input.\nbark: there was no code";
    assert!(seen.terminal.starts_with(says), "{seen:?}");
    // What cannot be is said before it asks.
    let terminal = Terminal::new();
    let mut command = self::command(&other, &["join", "a b"]);
    terminal.gives(&mut command);
    let seen = terminal.run(&mut command, &[]);
    assert!(!seen.terminal.contains("The code"), "{seen:?}");
}
