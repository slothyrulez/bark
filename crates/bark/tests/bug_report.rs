//! `bark report`: one file that shows what happened, and nothing private.

mod place;
mod server;

use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixListener;
use std::path::PathBuf;
use std::process::{Command, Output};
use std::time::Instant;

use bark_testkit::process;
use place::{BARK, Place};
use serde_json::{Value, json};
use server::Server;
use tempfile::TempDir;

/// The user, and whatever the user gave a name.
const PRIVATE: &str = "zebra";

struct User {
    place: Place,
    root: TempDir,
}

impl User {
    fn new() -> Self {
        place::extension("claude");
        let user = Self {
            place: Place::new(),
            root: tempfile::tempdir().unwrap(),
        };
        user.place.folders.prepare().unwrap();
        for folder in ["zebra-home", "bin", "here"] {
            fs::create_dir(user.path(folder)).unwrap();
        }
        user.claude("echo '2.1.7 (Claude Code)'");
        user
    }

    fn path(&self, path: &str) -> PathBuf {
        self.root.path().join(path)
    }

    fn claude(&self, does: &str) {
        let does = format!("#!/bin/sh\n{does}\n");
        process::write_program(&self.path("bin/claude"), &does);
    }

    fn configure(&self, config: &str) {
        fs::write(self.place.folders.config.join("config.toml"), config).unwrap();
    }

    fn run(&self) -> Output {
        let mut command = Command::new(BARK);
        command.arg("report").envs(self.place.environment());
        command.env("HOME", self.path("zebra-home"));
        command.env_remove("CLAUDE_CONFIG_DIR");
        command.env("USER", "zebra").env("HOSTNAME", "zebra-desk");
        command.env(
            "PATH",
            format!("{}:/usr/bin:/bin", self.path("bin").display()),
        );
        process::run(command.current_dir(self.path("here")))
    }

    /// What is in the file, which must be the only one.
    fn report(&self) -> String {
        let ran = self.run();
        assert!(ran.status.success(), "{ran:?}");
        let mut files = fs::read_dir(self.path("here")).unwrap();
        let file = files.next().unwrap().unwrap().path();
        assert!(files.next().is_none());
        let said = String::from_utf8(ran.stdout).unwrap();
        assert!(
            said.contains(file.file_name().unwrap().to_str().unwrap()),
            "{said}"
        );
        let report = fs::read_to_string(&file).unwrap();
        fs::remove_file(file).unwrap();
        assert!(!report.to_lowercase().contains(PRIVATE), "{report}");
        report
    }
}

/// Answers each question until the test is over.
fn node(place: &Place, answers: Vec<(&'static str, Value)>) {
    let listener = UnixListener::bind(place.folders.socket()).unwrap();
    std::thread::spawn(move || {
        while let Ok((mut client, _)) = listener.accept() {
            let mut question = String::new();
            let mut lines = BufReader::new(client.try_clone().unwrap());
            lines.read_line(&mut question).unwrap();
            let answer = answers.iter().find(|(word, _)| question.contains(word));
            let unknown =
                json!({"failed": "not a request that this version of bark knows (column 9)"});
            let answer = answer.map_or(&unknown, |(_, answer)| answer);
            let _ = writeln!(client, "{answer}");
        }
    });
}

fn has(report: &str, line: &str) {
    assert!(
        report.lines().any(|its| its == line),
        "{line:?} is not in\n{report}"
    );
}

#[test]
fn nothing_private_is_in_it() {
    let user = User::new();
    let key = |by: u8| bark_proto::SigningKey::from_bytes(&[by; 32]).machine_key();
    let ids: Vec<_> = (0..3).map(|_| bark_proto::MessageId::random()).collect();
    let status = json!({"status": {
        "machine": key(1),
        "log": {"Ok": "/home/zebra/node.log"},
        "history": {"steps": 7, "since": 0, "checked": [0, {"position": 3, "why": "missing"}]},
        "link": {"closed": "cannot listen on 192.0.2.1:7710: zebra0 is down"},
        "mailboxes": [
            [{"name": "zebra-web", "unread": 1, "waiting": 2, "conversation": "zebra-talk"}, "running"],
            [{"name": "zebra-api", "unread": 0, "waiting": 0}, "away"],
        ],
        "queues": [{"to": "zebra-db", "to_machine": key(2), "messages": 4, "since": 0,
            "held_back": "mailbox_full"}],
        "machines": [{"label": "zebra-lap", "key": key(2), "address": "192.0.2.7:7710",
            "is_connected": false, "why": "there is no answer from zebra-lap at 192.0.2.7", "since": 0}],
    }});
    let track = |id, from: &str, by, to: &str, at| {
        json!({"id": id, "from": from, "from_machine": key(by), "to": to, "to_machine": key(at),
            "bytes": 5, "behind": null, "in_reply_to": ids[0],
            "steps": [[1000, "queued"], [2000, {"held_back": "mailbox_full"}]]})
    };
    let log = json!({"log": [
        track(ids[0], "zebra-web", 1, "zebra-api", 1),
        track(ids[1], "zebra-db", 2, "zebra-web", 1),
        track(ids[2], "zebra-web", 3, "zebra-web", 1),
    ]});
    node(
        &user.place,
        vec![
            ("log", log),
            ("status", status),
            ("version", json!({"version": "9.9.9 (zebra)"})),
        ],
    );
    user.configure("listen = \"192.0.2.1:7000\"\nmessage_ttl = \"12h\"\n");
    let lines = [
        "2026-12-23 09:30:00+01:00 bark node: packets from 192.0.2.99, which is no paired machine, were ignored".into(),
        format!("2026-12-23 09:30:01+01:00 bark node: machine {} takes too long to read, so its connection is closed", key(2)),
        format!("2026-12-23 09:30:02+01:00 bark node: machine {} handed over message {}, zebra", key(4), ids[1]),
        "2026-12-23 09:30:03+01:00 bark node: cannot use /home/zebra/x: Permission denied (os error 13)".into(),
        "thread 'zebra' panicked at crates/bark-node/src/node.rs:12:5:".into(),
        "Zebra=1 (ZEBRA) \"zebra\" zebra@desk zebra: \u{1b}[2J zébra".into(),
    ];
    fs::write(user.place.folders.log(), lines.join("\n") + "\n").unwrap();
    fs::write(
        user.path("zebra-home/.claude.json"),
        "{\"mcpServers\": zebra",
    )
    .unwrap();

    let report = user.report();
    for part in ["192.0.2", "desk", "/home", "talk", "\u{1b}"] {
        assert!(!report.contains(part), "{part} is in\n{report}");
    }
    for by in 1..=4 {
        assert!(!report.contains(&key(by).to_string()), "{report}");
    }
    for id in &ids {
        assert!(!report.contains(&id.to_string()), "{report}");
    }

    for line in [
        "Claude Code: 2.1.7",
        concat!("bark-claude: ", env!("CARGO_PKG_VERSION")),
        "Node: 9.9.9 (***)",
        "listen: set, port 7000",
        "message_ttl: 43200 s",
        "Link: NOT open: cannot listen on address-1: *** is down",
        "  machine-2: not connected (there is no answer from *** at address-2)",
        "  session-1: running, 1 unread, 2 waiting",
        "  session-2: away, 0 unread, 0 waiting",
        "  session-3@machine-2: 4 messages, since 1970-01-01T00:00:00.000Z, its mailbox is full",
        "message-1: session-1 to session-2, 5 bytes, answers message-1",
        "message-2: session-3@machine-2 to session-1, 5 bytes, answers message-1",
        // The same name on another machine is another session.
        "message-3: session-4@machine-3 to session-1, 5 bytes, answers message-1",
        "  1970-01-01T00:00:01.000Z  queued",
        "  1970-01-01T00:00:02.000Z  held back: its mailbox is full",
        "2026-12-23T08:30:00Z bark node: packets from address-3, which is no paired machine, were ignored",
        "2026-12-23T08:30:01Z bark node: machine machine-2 takes too long to read, so its connection is closed",
        "2026-12-23T08:30:02Z bark node: machine key-1 handed over message message-2, ***",
        "2026-12-23T08:30:03Z bark node: cannot use ***: Permission denied (os error 13)",
        "thread '***' panicked at crates/bark-node/src/node.rs:12:5:",
    ] {
        has(&report, line);
    }
}

#[test]
fn it_can_be_followed_when_a_real_node_runs() {
    let user = User::new();
    let mut web = Server::ready(&user.place, "/src/zebra-web");
    let mut api = Server::ready(&user.place, "/src/zebra-api");
    // Only then do both have a mailbox.
    assert_eq!(
        (web.name(), api.name()),
        ("zebra-web".into(), "zebra-api".into())
    );
    web.works(
        "send",
        json!({"to": "zebra-api", "text": "zebra says hello"}),
    );
    let report = user.report();
    has(&report, "  session-1: running, 1 unread, 1 waiting");
    has(&report, "  session-2: running, 0 unread, 0 waiting");
    has(&report, "message-1: session-2 to session-1, 16 bytes");
    has(&report, "Link: off");
    has(&report, "Machines: none");
    has(&report, "listen: not set");
    drop(api);
}

/// That may be the bug.
#[test]
fn it_works_without_a_node() {
    let user = User::new();
    fs::write(
        user.place.folders.log(),
        "2026-12-23 09:30:00+00:00 bark node: the database failed: zebra\n",
    )
    .unwrap();
    let report = user.report();
    has(&report, "The node is not running.");
    has(
        &report,
        "2026-12-23T09:30:00Z bark node: the database failed: ***",
    );
    assert!(user.place.nodes().is_empty(), "it starts none");
}

#[test]
fn it_works_when_the_node_is_silent() {
    let user = User::new();
    let _silent = UnixListener::bind(user.place.folders.socket()).unwrap();
    let began = Instant::now();
    has(
        &user.report(),
        "the node does not answer. It may wait for a slow disk. `bark restart` starts another.",
    );
    assert!(began.elapsed().as_secs() < 12, "it asks only once");
}

#[test]
fn it_works_with_an_older_node() {
    let user = User::new();
    let own = bark_proto::SigningKey::from_bytes(&[1; 32]).machine_key();
    let status = json!({"status": {"machine": own, "queues": [], "log": null, "history": null,
        "link": null, "mailboxes": []}});
    node(&user.place, vec![("status", status)]);
    let report = user.report();
    has(&report, "Node: does not say, so it is an older one");
    has(
        &report,
        "The node does not know this question, so it is an older one.",
    );
}

#[test]
fn it_says_what_is_wrong_in_claude_code() {
    let user = User::new();
    let home = user.path("zebra-home");
    let report = user.report();
    has(&report, "Server: missing");
    has(&report, "Hooks: not as `bark setup` makes them");
    fs::create_dir(home.join(".claude")).unwrap();
    fs::write(
        home.join(".claude/settings.json"),
        r#"{"disableAllHooks": true}"#,
    )
    .unwrap();
    let server = json!({"mcpServers": {"bark": {"command": "/home/zebra/bark", "args": ["mcp"]}}});
    fs::write(home.join(".claude.json"), server.to_string()).unwrap();
    let report = user.report();
    has(&report, "Server: starts another bark than this one");
    has(&report, "All hooks are turned off (`disableAllHooks`).");
}

/// A mistake in the settings is shown with the line that has it.
#[test]
fn a_mistake_in_the_settings_does_not_show_them() {
    let user = User::new();
    user.configure("listen = \"zebra.example\"\n");
    let report = user.report();
    assert!(report.contains("expected an address"), "{report}");
    assert!(!report.contains("example"), "{report}");
}

#[test]
fn a_claude_that_hangs_or_says_something_else_holds_up_nothing() {
    let user = User::new();
    user.claude("echo zebra 1.2.3");
    has(&user.report(), "Claude Code: ***");
    user.claude("exec sleep 60");
    has(&user.report(), "Claude Code: does not answer");
    fs::remove_file(user.path("bin/claude")).unwrap();
    has(&user.report(), "Claude Code: not found");
}

/// Also with a child that has its output open.
#[test]
fn it_leaves_no_process_behind() {
    let user = User::new();
    let note = user.path("child");
    for (does, expected) in [
        (
            "sleep 61 & echo $! > CHILD; echo '2.1.7 (Claude Code)'",
            "2.1.7",
        ),
        ("sleep 61 & echo $! > CHILD; wait", "does not answer"),
    ] {
        user.claude(&does.replace("CHILD", note.to_str().unwrap()));
        has(&user.report(), &format!("Claude Code: {expected}"));
        let child = fs::read_to_string(&note).unwrap().trim().parse().unwrap();
        let child = rustix::process::Pid::from_raw(child).unwrap();
        bark_testkit::wait::poll_until("the child is gone", || {
            rustix::process::test_kill_process(child).is_err()
        });
    }
}

/// Where bark crashed stays in it. What only looks like that does not.
#[test]
fn only_places_in_bark_are_shown() {
    let user = User::new();
    let crates = bark_testkit::repository().join("crates");
    let mut places = vec!["crates/bark/src/mcp/tools.rs:12:5".to_owned()];
    for name in [
        "bark",
        "bark-client",
        "bark-proto",
        "bark-store",
        "bark-link",
        "bark-node",
    ] {
        for file in fs::read_dir(crates.join(name).join("src")).unwrap() {
            let file = file.unwrap().file_name().into_string().unwrap();
            if file.ends_with(".rs") {
                places.push(format!("crates/{name}/src/{file}:12:5"));
            }
        }
    }
    let log = user.place.folders.log();
    fs::write(&log, places.join("\n") + "\n").unwrap();
    let report = user.report();
    for place in &places {
        has(&report, place);
    }
    for other in [
        "crates/bark-zebra/src/node.rs:12:5",
        "crates/barkzebra.rs:1",
        "crates/bark/home/zebra/notes.rs",
        "crates/bark-node/src/zebra.rs:12:5",
        "crates/bark-node/src/zebra/node.rs:12:5",
        "crates/bark-node/src/node.rs:zebra",
    ] {
        fs::write(&log, format!("{other}\n")).unwrap();
        has(&user.report(), "***");
    }
}

#[test]
fn it_says_that_the_log_is_empty() {
    let user = User::new();
    fs::write(user.place.folders.log(), "").unwrap();
    has(&user.report(), "It is empty.");
}

#[test]
fn it_says_where_it_cannot_write() {
    let user = User::new();
    let here = user.path("here");
    fs::set_permissions(&here, fs::Permissions::from_mode(0o500)).unwrap();
    let ran = user.run();
    assert_eq!(ran.status.code(), Some(1));
    let said = String::from_utf8(ran.stderr).unwrap();
    // On a Mac the folder for temporary files is behind a link.
    let real = here.canonicalize().unwrap();
    let expected = format!("cannot write the report in {}: ", real.display());
    assert!(said.contains(&expected), "{said}");
}

/// Only the user may read it, and an older one stays.
#[test]
fn each_report_is_a_file_of_its_own() {
    let user = User::new();
    for _ in 0..2 {
        assert!(user.run().status.success());
    }
    let files: Vec<_> = fs::read_dir(user.path("here")).unwrap().flatten().collect();
    assert_eq!(files.len(), 2);
    for file in files {
        assert_eq!(file.metadata().unwrap().permissions().mode() & 0o777, 0o600);
    }
}

/// Otherwise a new error text would be all stars.
#[test]
fn it_knows_the_words_of_all_errors_of_bark() {
    let crates = bark_testkit::repository().join("crates");
    let mut texts = Vec::new();
    for name in [
        "bark-client",
        "bark-proto",
        "bark-store",
        "bark-link",
        "bark-node",
    ] {
        for file in fs::read_dir(crates.join(name).join("src")).unwrap() {
            let source = fs::read_to_string(file.unwrap().path()).unwrap();
            for text in source.split("#[error(\"").skip(1) {
                texts.push(text.split('"').next().unwrap().to_owned());
            }
        }
    }
    assert!(texts.len() > 40);
    let user = User::new();
    let mut log = String::new();
    for text in &texts {
        // Without what is filled in.
        let fixed: Vec<_> = text
            .split('{')
            .map(|part| part.rsplit('}').next().unwrap())
            .collect();
        log += &(fixed.join(" ") + "\n");
    }
    fs::write(user.place.folders.log(), &log).unwrap();
    let report = user.report();
    let unknown: Vec<_> = report
        .lines()
        .filter(|line| line.contains("***") && !line.contains("stands for"))
        .collect();
    assert!(
        unknown.is_empty(),
        "add their words to known_words.txt: {unknown:#?}"
    );
}
