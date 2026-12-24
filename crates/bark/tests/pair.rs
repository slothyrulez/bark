//! Two machines pair with the commands that the user types.

mod place;
mod server;

use std::fs;
use std::io::{BufRead, BufReader, Read};
use std::process::{Child, ChildStdout, Command, Output, Stdio};

use bark_testkit::network::own_address;
use bark_testkit::process;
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
    let words = said.split_whitespace();
    let code = words.skip_while(|word| *word != "join").nth(1);
    let code = code.unwrap_or_else(|| panic!("{said}")).into();
    Invite { code, child, says }
}

/// All that it wrote, except what the program itself stores under a key.
fn holds(place: &Place, what: &str) -> bool {
    let folders = [&place.folders.config, &place.folders.data];
    let files = folders.iter().flat_map(|it| fs::read_dir(it).unwrap());
    let mut files = files.map(|file| fs::read(file.unwrap().path()).unwrap());
    files.any(|bytes| bytes.windows(what.len()).any(|it| it == what.as_bytes()))
}

/// Neither what the commands say nor any file beside the keys, such as the log, holds a key.
fn keys_stay_apart(place: &Place) {
    let mut told: Vec<Vec<u8>> = fs::read_dir(&place.folders.data)
        .unwrap()
        .map(|file| fs::read(file.unwrap().path()).unwrap())
        .collect();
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
    let joined = works(&other, &["join", &inviting.code, "desk"]);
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
        &["unpair", ""],
    ] {
        assert!(!run(&one, args).status.success(), "{args:?}");
    }
}
