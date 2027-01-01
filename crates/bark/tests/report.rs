//! `bark status` and `bark log`, which say why a message did not arrive and never what it says.

mod place;
mod server;

use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::process::{Command, Output};

use bark_node::{signing_key, store_key};
use bark_store::Store;
use bark_testkit::process;
use bark_testkit::wait::poll_until;
use place::{BARK, Place};
use rustix::process::{Pid, Signal, kill_process};
use serde_json::{Value, json};
use server::Server;

fn bark(place: &Place, args: &[&str]) -> Output {
    let mut command = Command::new(BARK);
    command
        .args(args)
        .envs(place.environment())
        .env("CLAUDE_CODE_ENTRYPOINT", "cli")
        .env("CLAUDE_PID", std::process::id().to_string())
        .env("TZ", "UTC");
    process::run(&mut command)
}

fn works(place: &Place, args: &[&str]) -> String {
    let ran = bark(place, args);
    assert!(ran.status.success(), "{args:?}: {ran:?}");
    String::from_utf8(ran.stdout).unwrap()
}

fn parsed(said: &str) -> Value {
    serde_json::from_str(said).unwrap_or_else(|error| panic!("{error}: {said}"))
}

/// Takes the times out of the steps, and checks their form.
fn without_times(mut message: Value) -> Value {
    for step in message["steps"].as_array_mut().unwrap() {
        let at = step.as_object_mut().unwrap().remove("at").unwrap();
        is_time(&at);
    }
    message
}

/// Of the program, and so of a node that it has just started.
fn own_version(place: &Place) -> String {
    let said = works(place, &["--version"]);
    let version = said
        .strip_prefix("bark ")
        .and_then(|it| it.strip_suffix('\n'));
    version.unwrap_or_else(|| panic!("{said:?}")).to_owned()
}

fn is_time(at: &Value) {
    let at = at.as_str().unwrap();
    let shape: String = at
        .chars()
        .map(|char| if char.is_ascii_digit() { '0' } else { char })
        .collect();
    assert_eq!(shape, "0000-00-00T00:00:00.000Z");
}

fn configure(place: &Place, config: &str) {
    place.folders.prepare().unwrap();
    let path = place.folders.config.join("config.toml");
    fs::write(&path, config).unwrap();
}

/// The id that `send` said.
fn id(said: &str) -> String {
    let (_, id) = said.split_once(", id ").unwrap_or_else(|| panic!("{said}"));
    id.lines().next().unwrap().into()
}

/// What a line of the log says after its time.
fn steps(log: &str) -> Vec<&str> {
    let steps = log.lines().filter_map(|line| line.strip_prefix("  "));
    // "2026-12-21 05:12:03  "
    steps.map(|step| &step[21..]).collect()
}

#[test]
fn without_a_node_they_say_so_and_start_none() {
    let place = Place::new();
    for args in [&["status"][..], &["log"], &["log", "--check"]] {
        let ran = bark(&place, args);
        assert_eq!(ran.status.code(), Some(1));
        assert_eq!(String::from_utf8_lossy(&ran.stdout), "");
        let said = String::from_utf8(ran.stderr).unwrap();
        assert!(said.contains("the node is not running"), "{said}");
    }
    assert!(place.nodes().is_empty());
    assert!(!place.folders.data.exists());
}

#[test]
fn without_a_node_the_json_says_so_and_nothing_fails() {
    let place = Place::new();
    for args in [["status", "--json"], ["log", "--json"]] {
        let said = parsed(&works(&place, &args));
        assert_eq!(said, json!({"version": 1, "running": false}));
    }
    assert!(place.nodes().is_empty());
    assert!(!place.folders.data.exists());
    let ran = bark(&place, &["log", "--json", "--check"]);
    assert_eq!(ran.status.code(), Some(1));
}

/// Something holds its socket, so it runs: it may wait for a slow disk. To stop it would help nobody.
#[test]
fn a_node_that_is_slow_to_answer_is_not_called_broken() {
    let place = Place::new();
    place.folders.prepare().unwrap();
    let _silent = UnixListener::bind(place.folders.socket()).unwrap();
    let said = |seconds, what_now| {
        format!(
            "bark: the node did not answer in {seconds} seconds. It runs, so this computer or its disk may be busy. \
            {what_now}\n"
        )
    };
    let slow = |seconds| said(seconds, "Try again");
    let unsure = |seconds| {
        let see = "The node may still do what you asked: `bark peers` shows whether it did";
        said(seconds, see)
    };
    let cases = [
        (&["status"][..], slow(5)),
        (&["status", "--json"], slow(5)),
        (&["peers"], slow(5)),
        (&["log"], slow(5)),
        (&["log", "--check"], slow(5)),
        (&["test", "web"], slow(5)),
        (&["unpair", "laptop"], unsure(5)),
        // It takes the code back when nobody waits for the other machine any more.
        (&["invite", "laptop"], slow(10)),
        (&["join", "zebra", "desk"], unsure(20)),
    ];
    std::thread::scope(|all| {
        for (args, expected) in &cases {
            let place = &place;
            all.spawn(move || {
                let ran = bark(place, args);
                assert_eq!(ran.status.code(), Some(1), "{args:?}");
                assert_eq!(ran.stdout, b"", "{args:?}");
                assert_eq!(
                    String::from_utf8(ran.stderr).unwrap(),
                    *expected,
                    "{args:?}"
                );
            });
        }
    });
}

/// Its first answer may come in time and the next one not. Then nobody knows yet whether there is such a session.
#[test]
fn a_node_that_becomes_slow_during_a_test_does_not_put_it_down_to_the_session() {
    let place = Place::new();
    place.folders.prepare().unwrap();
    let listener = UnixListener::bind(place.folders.socket()).unwrap();
    let node = std::thread::spawn(move || {
        let hears = || {
            let (client, _) = listener.accept().unwrap();
            let mut client = BufReader::new(client);
            let mut request = String::new();
            client.read_line(&mut request).unwrap();
            (client, request)
        };
        let (mut client, request) = hears();
        assert_eq!(request, "\"version\"\n");
        writeln!(client.get_mut(), "{}", json!({"version": "0.2.0"})).unwrap();
        let (mut client, request) = hears();
        assert_eq!(request, "{\"test\":\"web\"}\n");
        // Until whoever asked has gone.
        assert_eq!(client.read_line(&mut String::new()).unwrap(), 0);
    });
    let ran = bark(&place, &["test", "web"]);
    assert_eq!(ran.status.code(), Some(1));
    let expected = "bark: nobody said in time that web heard the test. This computer or its disk may be busy: try \
        again. If you see this each time, and web says nothing about a test either, web may be from an older bark: \
        start it again\n";
    assert_eq!(String::from_utf8(ran.stderr).unwrap(), expected);
    node.join().unwrap();
}

#[test]
fn they_show_where_each_message_is_and_why() {
    let place = Place::new();
    configure(&place, "mailbox_max_messages = 1\n");
    let mut web = Server::ready(&place, "/src/web");
    assert_eq!(web.name(), "web");
    let mut api = Server::ready(&place, "/src/api");
    assert_eq!(api.name(), "api");
    let first = id(&web.works("send", json!({"to": "api", "text": "hello"})));
    let said = web.works("send", json!({"to": "api", "text": "again"}));
    let second = id(&said);
    let waits = "api: waits, its mailbox is full, bark keeps trying";
    assert_eq!(said, format!("{waits}, id {second}"));

    let status = works(&place, &["status"]);
    // The first says the version.
    let lines: Vec<_> = status.lines().skip(1).collect();
    let machine = lines[0].strip_prefix("Machine: ").unwrap();
    assert!(machine.len() > 40, "{status}");
    let history = lines[4].strip_prefix("History: 4 steps since ").unwrap();
    assert_eq!(&history[19..], ", whole when checked just now", "{status}");
    let log_file = format!("Log of the node: {}", place.folders.log().display());
    let rest = [
        "Link: off, because `listen` is not configured",
        "Paired machines: none",
        &log_file,
        lines[4],
        "",
        "Mailboxes:",
        "  api (Claude Code): running, 1 unread, 1 waiting for an acknowledgement",
        "  web (Claude Code): running",
        "",
        "Queued:",
        "  for api: 1 message, since just now, held back: its mailbox is full",
    ];
    assert_eq!(lines[1..], rest, "{status}");

    let log = works(&place, &["log"]);
    assert!(log.starts_with(&format!("{first}  web to api, 5 bytes\n")));
    assert!(log.contains(&format!("\n{second}  web to api, 5 bytes\n")));
    let full = "held back: its mailbox is full";
    assert_eq!(steps(&log), ["queued", "delivered", "queued", full]);
    let time = log.lines().nth(1).unwrap().trim_start();
    let shape: String = time[..19]
        .chars()
        .map(|char| if char.is_ascii_digit() { '0' } else { char })
        .collect();
    assert_eq!(shape, "0000-00-00 00:00:00", "{log}");

    // Neither has told anybody anything.
    assert_eq!(api.inbox()["messages"][0]["id"], *first);
    api.works("ack", json!({"ids": [first]}));
    let log = works(&place, &["log", &first]);
    assert_eq!(
        steps(&log),
        ["queued", "delivered", "listed", "acknowledged"]
    );
    let log = works(&place, &["log", "--last", "1"]);
    assert!(log.starts_with(&second), "{log}");
    assert_eq!(steps(&log), ["queued", full, "delivered"]);
    let status = works(&place, &["status"]);
    assert!(status.ends_with("\nQueued: nothing\n"), "{status}");

    let unknown = "00000000-0000-4000-8000-000000000000";
    let said = works(&place, &["log", unknown]);
    assert!(
        said.contains("no message") && said.contains(unknown),
        "{said}"
    );
    for wrong in [&["nonsense"][..], &["--last", "0"], &["--last", "1001"]] {
        let ran = bark(&place, &[&["log"], wrong].concat());
        assert_eq!(ran.status.code(), Some(1), "{wrong:?}");
    }
    let third = id(&web.works("send", json!({"to": "api", "text": "3"})));
    let last = id(&web.works("send", json!({"to": "api", "text": "4"})));
    assert_eq!(steps(&works(&place, &["log", &third])), ["queued", full]);
    let behind = format!("waits for the one before it, {full}");
    assert_eq!(steps(&works(&place, &["log", &last])), ["queued", &behind]);
}

/// What `bark setup` found when it last looked is said for so long as the agent program is on this computer and
/// bark is not in it. Nothing is started for that, and whoever took bark out is not reminded.
#[test]
fn status_names_an_agent_program_that_bark_is_not_in() {
    let place = Place::new();
    let mut web = Server::ready(&place, "/src/web");
    assert_eq!(web.name(), "web");
    let programs = tempfile::tempdir().unwrap();
    let started = programs.path().join("started");
    for program in ["claude", "codex"] {
        let notes = format!("#!/bin/sh\necho {program} >> '{}'\n", started.display());
        process::write_program(&programs.path().join(program), &notes);
    }
    let status = |record: &str, args: &[&str]| {
        fs::write(place.folders.data.join("agents.json"), record).unwrap();
        let mut command = Command::new(BARK);
        command.arg("status").args(args);
        command
            .envs(place.environment())
            .env("PATH", programs.path());
        let ran = process::run(&mut command);
        assert!(ran.status.success(), "{ran:?}");
        String::from_utf8(ran.stdout).unwrap()
    };
    // After all that the node says.
    let last = |record: &str| {
        let said = status(record, &[]);
        let (_, last) = said.split_once("\nQueued: nothing\n").expect(&said);
        last.to_owned()
    };
    let line = |name: &str, word: &str| {
        format!(
            "bark has something to add in {name}: `bark setup {word}` shows it, `bark setup {word} --remove` ends \
            this line.\n"
        )
    };
    let record = |claude: &str, codex: &str, agy: &str| {
        json!({"version": 1, "agents": {"claude": claude, "codex": codex, "agy": agy}}).to_string()
    };
    // One that was not there when setup looked, and is now, is as one that bark is not in. `agy` is still not there.
    let both = format!(
        "\n{}{}",
        line("Claude Code", "claude"),
        line("Codex", "codex")
    );
    assert_eq!(last(&record("not_in", "not_found", "not_in")), both);
    let one = format!("\n{}", line("Codex", "codex"));
    assert_eq!(last(&record("in", "not_in", "not_found")), one);
    assert_eq!(last(&record("in", "not_wanted", "not_found")), "");
    // A file that bark did not write so, or no file, says nothing.
    let other = r#"{"version": 2, "agents": {"codex": "not_in"}}"#;
    for none in [
        "{",
        "",
        other,
        r#"{"version": 1, "agents": {"codex": "no"}}"#,
    ] {
        assert_eq!(last(none), "", "{none}");
    }
    fs::remove_file(place.folders.data.join("agents.json")).unwrap();
    let said = works(&place, &["status"]);
    assert!(said.ends_with("\nQueued: nothing\n"), "{said}");
    // It is a hint for somebody who reads, and no part of what a program gets.
    let json = status(&record("not_in", "not_in", "not_in"), &["--json"]);
    assert!(
        !json.contains("setup") && !json.contains("not_in"),
        "{json}"
    );
    assert!(!started.exists(), "{:?}", fs::read_to_string(&started));
}

#[test]
fn status_names_the_log_of_the_node() {
    let place = Place::new();
    let log = place.folders.log().display().to_string();
    let without = bark(&place, &["status"]);
    let said = String::from_utf8(without.stderr).unwrap();
    assert!(!said.contains(&log), "there is none yet: {said}");
    let mut web = Server::ready(&place, "/src/web");
    assert_eq!(web.name(), "web");
    let said = works(&place, &["status"]);
    assert!(said.contains(&format!("Log of the node: {log}")), "{said}");
    drop(web);
    place.kill();

    // One that others can read is not used, and nothing says so by itself.
    let open = fs::Permissions::from_mode(0o644);
    fs::set_permissions(place.folders.log(), open).unwrap();
    let mut web = Server::ready(&place, "/src/web");
    assert_eq!(web.name(), "web");
    let said = works(&place, &["status"]);
    assert!(said.contains("The node has no log: "), "{said}");
    assert!(!said.contains("Log of the node"), "{said}");
    drop(web);
    place.kill();

    let mut node = place.command().spawn().unwrap();
    poll_until("one in the foreground runs", || {
        bark(&place, &["status"]).status.success()
    });
    let said = works(&place, &["status"]);
    assert!(!said.contains(&log), "it writes to the terminal: {said}");
    node.kill().unwrap();
    node.wait().unwrap();

    let without = bark(&place, &["status"]);
    let said = String::from_utf8(without.stderr).unwrap();
    assert!(said.contains(&log), "{said}");
}

#[test]
fn a_check_of_the_history_says_that_it_is_whole() {
    let place = Place::new();
    let mut web = Server::ready(&place, "/src/web");
    assert_eq!(web.name(), "web");
    assert_eq!(
        works(&place, &["log", "--check"]),
        "The history is whole. It has no steps yet.\n"
    );
    let status = works(&place, &["status"]);
    let line = "\nHistory: no steps yet, whole when checked just now\n";
    assert!(status.contains(line), "{status}");
    web.works("send", json!({"to": "web", "text": "hello"}));
    let said = works(&place, &["log", "--check"]);
    let rest = said.strip_prefix("The history is whole. It has 2 steps since ");
    assert_eq!(
        rest.unwrap().len(),
        "2026-12-21 05:12:03.\n".len(),
        "{said}"
    );
    for wrong in [
        &["--last", "3"][..],
        &["00000000-0000-4000-8000-000000000000"],
    ] {
        let ran = bark(&place, &[&["log", "--check"], wrong].concat());
        assert_eq!(ran.status.code(), Some(1), "{wrong:?}");
    }
}

/// Bark goes on, says so everywhere, and repairs nothing.
#[tokio::test]
async fn a_history_that_was_changed_is_said_to_be_broken() {
    let place = Place::new();
    place.folders.prepare().unwrap();
    let key = store_key(&place.folders, None).unwrap();
    signing_key(&place.folders, None).unwrap();
    let mut migrations = Store::migrations().to_vec();
    // One step was there, and somebody took it out.
    let last = migrations.pop().unwrap();
    let edited = format!("{last}; UPDATE history_ends SET last = 1");
    migrations.push(&edited);
    let store = Store::open_with(&place.folders.database(), &key, &migrations).await;
    store.unwrap().close().await.unwrap();

    let mut web = Server::ready(&place, "/src/web");
    assert_eq!(web.name(), "web");
    let why = "step 1 is missing";
    let status = works(&place, &["status"]);
    let line = format!("\nHistory: no steps yet, BROKEN when checked just now: {why}\n");
    assert!(status.contains(&line), "{status}");
    web.works("send", json!({"to": "web", "text": "hello"}));
    for _ in 0..2 {
        let ran = bark(&place, &["log", "--check"]);
        assert_eq!(ran.status.code(), Some(1));
        let said = String::from_utf8(ran.stdout).unwrap();
        assert!(
            said.starts_with(&format!("The history is BROKEN: {why}.\n")),
            "{said}"
        );
    }
    let log = fs::read_to_string(place.folders.log()).unwrap();
    let line = format!("the history is broken: {why}\n");
    // At the start, and each time that somebody asked.
    assert_eq!(log.matches(&line).count(), 3, "{log}");
}

/// The history fits, but `bark log` shows a message that it does not have.
#[tokio::test]
async fn a_message_that_nobody_sent_breaks_the_history() {
    let place = Place::new();
    place.folders.prepare().unwrap();
    let key = store_key(&place.folders, None).unwrap();
    signing_key(&place.folders, None).unwrap();
    let mut migrations = Store::migrations().to_vec();
    let last = migrations.pop().unwrap();
    let id = "67e55044-10b1-426f-9247-bb680e5fe0c8";
    let edited = format!(
        "{last}; INSERT INTO outbox (id, from_session, to_machine, to_session, state, ended_at, expires_at,
            queued_at, bytes, turn)
        VALUES ('{id}', 'web', '{0}', 'db', 'acked', {1}, {1}, {1}, 5, 1)",
        bark_proto::SigningKey::from_bytes(&[2; 32]).machine_key(),
        4_000_000_000_000_i64,
    );
    migrations.push(&edited);
    let store = Store::open_with(&place.folders.database(), &key, &migrations).await;
    store.unwrap().close().await.unwrap();

    let mut web = Server::ready(&place, "/src/web");
    assert_eq!(web.name(), "web");
    let why = format!("message {id} is in `bark log`, but not in the history");
    let ran = bark(&place, &["log", "--check"]);
    assert_eq!(ran.status.code(), Some(1), "{ran:?}");
    assert_eq!(
        String::from_utf8(ran.stdout).unwrap(),
        format!(
            "The history is BROKEN: {why}.\nIt has no steps yet. Bark goes on, and repairs nothing.\n"
        )
    );
    let status = works(&place, &["status"]);
    let line = format!("\nHistory: no steps yet, BROKEN when checked just now: {why}\n");
    assert!(status.contains(&line), "{status}");
}

/// Other programs read this. What is here must stay, or the version goes up.
#[test]
fn other_programs_get_the_same_as_json() {
    let place = Place::new();
    configure(&place, "mailbox_max_messages = 1\n");
    let mut web = Server::ready(&place, "/src/web");
    assert_eq!(web.name(), "web");
    let mut api = Server::ready(&place, "/src/api");
    assert_eq!(api.name(), "api");
    let mut send = |to: &str| id(&web.works("send", json!({"to": to, "text": "hello"})));
    let (first, second, third) = (send("api"), send("api"), send("api"));

    // The session is what started the server: here, this test.
    let mut status = parsed(&works(&place, &["status", "--json"]));
    let started = if cfg!(target_os = "linux") {
        let stat = fs::read_to_string("/proc/self/stat").unwrap();
        let (_, rest) = stat.rsplit_once(") ").unwrap();
        rest.split(' ').nth(19).unwrap().parse().unwrap()
    } else {
        let started = status["mailboxes"][0]["process"]["started"]
            .as_u64()
            .unwrap();
        let now = std::time::UNIX_EPOCH.elapsed().unwrap().as_secs();
        assert!((now - 600..=now).contains(&started), "{started}");
        started
    };
    let process = json!({"pid": std::process::id(), "started": started});
    let queued = status["queued"][0].as_object_mut().unwrap();
    is_time(&queued.remove("since").unwrap());
    let last_step = |status: &mut Value| {
        let number = status.as_object_mut().unwrap().remove("last_step");
        number.and_then(|it| it.as_i64()).unwrap()
    };
    let before = last_step(&mut status);
    assert!(before > 0, "{before}");
    let expected = json!({
        "version": 1,
        "running": true,
        "node_version": own_version(&place),
        "mailboxes": [
            {"id": "2", "name": "api", "state": "running", "unread": 1, "waiting": 1,
                "process": process, "agent": "claude"},
            {"id": "1", "name": "web", "state": "running", "unread": 0, "waiting": 0,
                "process": process, "agent": "claude"},
        ],
        "machines": [],
        "queued": [{"to": "api", "messages": 2, "held_back": "mailbox_full",
            "senders": [{"mailbox": "1", "name": "web", "messages": 2}]}],
    });
    assert_eq!(status, expected);
    // Nothing happened since.
    let mut again = parsed(&works(&place, &["status", "--json"]));
    assert_eq!(last_step(&mut again), before);

    let log = |args: &[&str]| {
        let log = parsed(&works(&place, &[&["log", "--json"], args].concat()));
        assert_eq!(
            (&log["version"], &log["running"]),
            (&json!(1), &json!(true))
        );
        let messages = log["messages"].as_array().unwrap().clone();
        messages.into_iter().map(without_times).collect::<Vec<_>>()
    };
    let message = |id: &str, more: Value, steps: Value| {
        let mut message = json!({"id": id, "from": "web", "from_mailbox": "1", "to": "api",
            "to_mailbox": "2", "bytes": 5, "steps": steps});
        let more = more.as_object().unwrap().clone();
        message.as_object_mut().unwrap().extend(more);
        message
    };
    let full = json!({"step": "held_back", "reason": "mailbox_full"});
    let delivered = json!([{"step": "queued"}, {"step": "delivered"}]);
    assert_eq!(
        log(&[]),
        [
            message(&first, json!({}), delivered),
            message(&second, json!({}), json!([{"step": "queued"}, full])),
            message(
                &third,
                json!({"behind": "mailbox_full"}),
                json!([{"step": "queued"}])
            ),
        ]
    );
    assert_eq!(log(&["--last", "1"]).len(), 1);
    assert!(log(&["00000000-0000-4000-8000-000000000000"]).is_empty());

    assert_eq!(api.inbox()["messages"][0]["id"], *first);
    let answer = json!({"to": "web", "text": "yes", "in_reply_to": first});
    let answer = id(&api.works("send", answer));
    let steps = json!([{"step": "queued"}, {"step": "delivered"}, {"step": "listed"},
        {"step": "acknowledged"}]);
    assert_eq!(log(&[&first])[0]["steps"], steps);
    assert_eq!(log(&[&answer])[0]["in_reply_to"], *first);
    // The first was listed and acknowledged, the next one moved up, and the answer went its way.
    let mut after = parsed(&works(&place, &["status", "--json"]));
    assert!(last_step(&mut after) >= before + 4, "{after}");
}

/// The number is asked for first. If it were newer than the rest, whoever waits for the next number would
/// never see the step in between. A node of 0.2.0 does not know the request: then only the number is missing.
#[test]
fn the_number_of_the_last_step_is_read_first_and_an_older_node_has_none() {
    for known in [true, false] {
        let place = Place::new();
        place.folders.prepare().unwrap();
        let listener = UnixListener::bind(place.folders.socket()).unwrap();
        let key = bark_proto::SigningKey::from_bytes(&[1; 32]).machine_key();
        let node = std::thread::spawn(move || {
            let mut asked = Vec::new();
            for _ in 0..4 {
                let (mut client, _) = listener.accept().unwrap();
                let mut request = String::new();
                let mut lines = BufReader::new(client.try_clone().unwrap());
                lines.read_line(&mut request).unwrap();
                let unknown = "not a request that this version of bark knows (column 11)";
                let reply = match request.trim() {
                    "\"last_step\"" if known => json!({"last_step": 12}),
                    "\"last_step\"" => json!({"failed": unknown}),
                    "\"status\"" => json!({"status": {"machine": key, "queues": [],
                        "log": null, "history": null, "link": null,
                        "mailboxes": [[{"name": "api", "unread": 0, "waiting": 0}, "away"]]}}),
                    "\"processes\"" => json!({"processes": []}),
                    _ => json!({"version": "9.9.9"}),
                };
                writeln!(client, "{reply}").unwrap();
                asked.push(request.trim().to_owned());
            }
            asked
        });
        let said = parsed(&works(&place, &["status", "--json"]));
        let mut expected = json!({"version": 1, "running": true, "node_version": "9.9.9",
            "mailboxes": [{"name": "api", "state": "away", "unread": 0, "waiting": 0}],
            "machines": [], "queued": []});
        if known {
            expected["last_step"] = json!(12);
        }
        assert_eq!(said, expected);
        let asked = node.join().unwrap();
        assert_eq!(asked[..2], ["\"last_step\"", "\"status\""], "{asked:?}");
    }
}

/// So that a program can put the copies of one together.
#[test]
fn a_copy_of_a_message_to_everybody_says_which_one_it_is_of() {
    let place = Place::new();
    place.folders.prepare().unwrap();
    let listener = UnixListener::bind(place.folders.socket()).unwrap();
    let key = bark_proto::SigningKey::from_bytes(&[1; 32]).machine_key();
    let ids = [(); 3].map(|()| bark_proto::MessageId::random());
    let track = |id, to: &str| {
        json!({"id": id, "from": "web", "from_machine": key, "to": to, "to_machine": key,
            "bytes": 5, "behind": null, "steps": [[1000, "queued"]]})
    };
    let mut copy = track(ids[0], "api");
    copy["broadcast"] = json!(ids[2]);
    let log = json!({"log": [copy, track(ids[1], "api")]});
    let status = json!({"status": {"machine": key, "queues": [], "log": null, "history": null,
        "link": null, "mailboxes": []}});
    let node = std::thread::spawn(move || {
        for reply in [&log, &status] {
            let (mut client, _) = listener.accept().unwrap();
            let mut lines = BufReader::new(client.try_clone().unwrap());
            lines.read_line(&mut String::new()).unwrap();
            writeln!(client, "{reply}").unwrap();
        }
    });
    let said = parsed(&works(&place, &["log", "--json"]));
    assert_eq!(said["messages"][0]["broadcast"], json!(ids[2]));
    assert_eq!(said["messages"][1].get("broadcast"), None);
    node.join().unwrap();
}

/// It refuses fields that it does not know, so what it asks for must not get any.
#[test]
fn an_older_bark_status_understands_this_node() {
    let place = Place::new();
    let mut web = Server::ready(&place, "/src/web");
    assert_eq!(web.name(), "web");
    let mut node = UnixStream::connect(place.folders.socket()).unwrap();
    node.set_read_timeout(Some(process::LIMIT)).unwrap();
    writeln!(node, "\"status\"").unwrap();
    let mut reply = String::new();
    BufReader::new(node).read_line(&mut reply).unwrap();
    let reply = parsed(&reply);
    let mut fields: Vec<_> = reply["status"].as_object().unwrap().keys().collect();
    fields.sort();
    let known = [
        "history",
        "link",
        "log",
        "machine",
        "machines",
        "mailboxes",
        "queues",
    ];
    assert_eq!(fields, known);
}

/// One word that no message, name or error text has by itself.
const MARK: &str = "xyzzy";

/// Through every way a text can take, also the wrong ones.
#[test]
fn no_text_is_in_any_output_or_log() {
    place::extension("claude");
    let place = Place::new();
    configure(
        &place,
        "mailbox_max_messages = 1\nmessage_max_bytes = 100\nmessage_ttl = \"4s\"\n",
    );
    // This makes the node write something.
    let open = fs::Permissions::from_mode(0o755);
    fs::set_permissions(&place.folders.config, open).unwrap();
    let mut node = place.command().arg("--background").spawn().unwrap();
    poll_until("the node runs", || {
        bark(&place, &["status"]).status.success()
    });

    let mut shown = Vec::new();
    let look = |shown: &mut Vec<String>| {
        for args in [
            &["status"][..],
            &["log"],
            &["log", "--check"],
            &["status", "--json"],
            &["log", "--json"],
            &["hook", "unread"],
        ] {
            let Output { stdout, stderr, .. } = bark(&place, args);
            shown.extend([stdout, stderr].map(|said| String::from_utf8(said).unwrap()));
        }
    };
    let mut web = Server::ready(&place, "/src/web");
    assert_eq!(web.name(), "web");
    let mut api = Server::ready(&place, "/src/api");
    assert_eq!(api.name(), "api");
    look(&mut shown);

    let text = format!("{MARK} \u{1b}[1m");
    let delivered = web.works("send", json!({"to": "api", "text": text}));
    let queued = web.works(
        "send",
        json!({"to": "api", "json": true, "text": format!("[\"{MARK}\"]")}),
    );
    look(&mut shown);
    let unread = shown.iter().any(|said| said.contains("from session web"));
    assert!(unread, "the hook counts them: {shown:?}");
    let Output { stdout, stderr, .. } = bark(&place, &["hook", "wait"]);
    let woken = String::from_utf8([stdout, stderr].concat()).unwrap();
    assert!(woken.contains("1 new from session web"), "{woken}");
    shown.push(woken);
    // It is really there.
    let read = api.inbox();
    assert!(read.to_string().contains(MARK), "{read}");
    let first = read["messages"][0]["id"].clone();
    shown.extend([delivered.clone(), queued.clone()]);
    shown.push(web.fails("send", json!({"to": "nobody", "text": MARK})));
    shown.push(web.fails("send", json!({"to": "api", "text": MARK.repeat(50)})));
    let answer = json!({"to": "web", "text": MARK, "in_reply_to": first});
    shown.push(api.works("send", answer));
    look(&mut shown);

    // Requests that are wrong, with the text where an error might quote it.
    let mut raw = UnixStream::connect(place.folders.socket()).unwrap();
    raw.set_read_timeout(Some(process::LIMIT)).unwrap();
    let mut replies = BufReader::new(raw.try_clone().unwrap());
    for request in [
        json!({ MARK: 1 }),
        json!({"send": { MARK: 1 }}),
        json!({"send": {"to": MARK, "text": MARK}}),
        json!({"ack": [MARK]}),
        json!({"log": {"id": MARK, "at_most": 1}}),
        json!(MARK),
    ] {
        writeln!(raw, "{request}").unwrap();
        let mut reply = String::new();
        replies.read_line(&mut reply).unwrap();
        assert!(reply.contains("failed"), "{request}: {reply}");
        shown.push(reply);
    }
    writeln!(raw, "{{\"{MARK}").unwrap();

    poll_until("what nobody read has expired", || {
        let _: Value = web.inbox();
        works(&place, &["log"]).contains("expired")
    });
    look(&mut shown);
    let log = works(&place, &["log"]);
    for sent in [&delivered, &queued] {
        assert!(log.contains(&id(sent)), "{log}");
    }
    assert!(log.contains("web to api"), "{log}");

    kill_process(Pid::from_child(&node), Signal::TERM).unwrap();
    process::ended(&mut node);
    let said = fs::read_to_string(place.folders.log()).unwrap();
    assert!(said.contains("bark node: "), "it writes a log: {said:?}");
    shown.push(said);
    for said in &shown {
        assert!(!said.contains(MARK), "{said}");
    }
}

/// A machine that was paired just now stands out: an agent may have done it through its shell.
#[tokio::test]
async fn status_says_since_when_each_machine_is_paired() {
    use bark_proto::SigningKey;
    use bark_store::Partner;
    let place = Place::new();
    place.folders.prepare().unwrap();
    let key = store_key(&place.folders, None).unwrap();
    let own = signing_key(&place.folders, None).unwrap().machine_key();
    let now = std::time::SystemTime::now();
    // attic was paired long ago, and again with another link key an hour ago.
    let pairings = [
        ("nook", 2, 2, 3),
        ("nano", 3, 3, 25),
        ("attic", 4, 4, 50),
        ("attic", 4, 9, 1),
    ];
    for (label, machine, link, ago) in pairings {
        let at = now - std::time::Duration::from_secs(ago * 60 * 60);
        let store = Store::open(&place.folders.database(), &key).await.unwrap();
        let mut store = store.with_clock(move || at);
        let partner = Partner {
            machine: SigningKey::from_bytes(&[machine; 32]).machine_key(),
            link: [link; 32],
            address: "192.0.2.7:7710".parse().unwrap(),
        };
        store
            .pair(&own, &label.parse().unwrap(), &partner)
            .await
            .unwrap();
        store.close().await.unwrap();
    }
    let mut web = Server::ready(&place, "/src/web");
    assert_eq!(web.name(), "web");
    for args in [["status"], ["peers"]] {
        let said = works(&place, &args);
        let line = |label: &str| {
            let line = said
                .lines()
                .find(|line| line.starts_with(&format!("  {label}: ")));
            line.unwrap_or_else(|| panic!("{said}")).to_owned()
        };
        let (nook, nano) = (line("nook"), line("nano"));
        assert!(line("attic").ends_with(", NEW"), "{said}");
        assert!(
            nook.contains(", paired since ") && nook.ends_with(", NEW"),
            "{said}"
        );
        assert!(
            nano.contains(", paired since ") && !nano.contains("NEW"),
            "{said}"
        );
    }
    let status = parsed(&works(&place, &["status", "--json"]));
    let machines = status["machines"].as_array().unwrap();
    assert_eq!(machines.len(), 3);
    // A name can change, so each has the key that `bark peers` prints.
    let peers = works(&place, &["peers"]);
    for machine in machines {
        assert_eq!(machine["connected"], false);
        is_time(&machine["paired_at"]);
        let (name, key) = (machine["name"].as_str(), machine["key"].as_str());
        let line = format!(
            "  {}: not connected, at 192.0.2.7:7710, {}, paired",
            name.unwrap(),
            key.unwrap()
        );
        assert!(peers.contains(&line), "{line}\n{peers}");
    }
}

/// By the label that the user gave the machine, and by its key once it is not paired any more. For other programs the
/// key is always beside it, because a label can change.
#[tokio::test]
async fn the_log_names_a_session_on_another_machine_by_the_label_of_its_machine() {
    use bark_proto::{Draft, SigningKey, Text};
    use bark_store::{Limits, Partner};
    let place = Place::new();
    place.folders.prepare().unwrap();
    let key = store_key(&place.folders, None).unwrap();
    let own = signing_key(&place.folders, None).unwrap().machine_key();
    let mut store = Store::open(&place.folders.database(), &key).await.unwrap();
    let machine = |by: u8| SigningKey::from_bytes(&[by; 32]);
    let partner = Partner {
        machine: machine(2).machine_key(),
        link: [2; 32],
        address: "192.0.2.7:7710".parse().unwrap(),
    };
    store
        .pair(&own, &"laptop".parse().unwrap(), &partner)
        .await
        .unwrap();
    assert_eq!(place::enter_here(&mut store).await.as_str(), "web");
    let limits = Limits {
        message_bytes: 100,
        mailbox_messages: 10,
    };
    for by in [2, 3] {
        let message = machine(by).sign(Draft {
            id: bark_proto::MessageId::random(),
            from: "api".parse().unwrap(),
            from_id: None,
            to: "web".parse().unwrap(),
            to_machine: own,
            in_reply_to: None,
            depth: 0,
            broadcast: None,
            no_hurry: false,
            sent_at_ms: 0,
            content_type: None,
            text: Text::from("hello"),
        });
        let from = machine(by).machine_key();
        let hour = std::time::Duration::from_secs(3600);
        let received = store.receive(&own, &from, &message, hour, &limits).await;
        assert_eq!(received.unwrap(), bark_store::Received::Accepted);
    }
    store.close().await.unwrap();
    let mut web = Server::ready(&place, "/src/web");
    assert_eq!(web.name(), "web");
    let said = works(&place, &["log"]);
    let firsts: Vec<_> = said.lines().filter(|line| !line.starts_with(' ')).collect();
    assert!(firsts[0].contains("  api@laptop to web, "), "{said}");
    let unpaired = format!("  api on machine {} to web, ", machine(3).machine_key());
    assert!(firsts[1].contains(&unpaired), "{said}");
    let said = parsed(&works(&place, &["log", "--json"]));
    let froms = [0, 1].map(|at| said["messages"][at]["from"].clone());
    let unpaired = format!("api@{}", machine(3).machine_key());
    assert_eq!(froms, [json!("api@laptop"), json!(unpaired)]);
    let keys = [2, 3].map(|by| json!(machine(by).machine_key()));
    for (message, key) in said["messages"].as_array().unwrap().iter().zip(keys) {
        assert_eq!(message["from_mailbox"], Value::Null);
        assert_eq!(message["to_mailbox"], "1");
        assert_eq!(message["steps"][0]["step"], "arrived");
        assert_eq!(message["from_machine"], key);
        // It came to this machine, which needs no key.
        assert_eq!(message.get("to_machine"), None);
    }

    let sent = id(&web.works("send", json!({"to": "api@laptop", "text": "hello"})));
    let said = parsed(&works(&place, &["log", "--json", &sent]));
    let message = &said["messages"][0];
    assert_eq!(message["to"], "api@laptop");
    assert_eq!(message["to_machine"], json!(machine(2).machine_key()));
    assert_eq!(message.get("from_machine"), None);

    works(&place, &["unpair", "laptop"]);
    let said = parsed(&works(&place, &["log", "--json", &sent]));
    let message = &said["messages"][0];
    let unpaired = format!("api@{}", machine(2).machine_key());
    assert_eq!(message["to"], json!(unpaired));
    assert_eq!(message["to_machine"], json!(machine(2).machine_key()));
}

#[test]
fn each_mailbox_has_its_process_and_only_a_lost_machine_says_why() {
    let place = Place::new();
    place.folders.prepare().unwrap();
    let listener = UnixListener::bind(place.folders.socket()).unwrap();
    let key = |by: u8| bark_proto::SigningKey::from_bytes(&[by; 32]).machine_key();
    let machine = |label: &str, by, is_connected| {
        json!({"label": label, "key": key(by), "address": "192.0.2.7:7710",
            "is_connected": is_connected, "why": "it is asleep"})
    };
    let status = json!({"status": {
        "machine": key(1), "queues": [], "log": null, "history": null, "link": null,
        "mailboxes": [
            [{"name": "api", "unread": 0, "waiting": 0}, "running"],
            [{"name": "old", "unread": 0, "waiting": 0}, "away"],
            [{"name": "web", "unread": 0, "waiting": 0}, "listening"],
        ],
        "machines": [machine("attic", 2, true), machine("nook", 3, false)],
    }});
    let (api, web) = (
        json!({"pid": 11, "started": 1}),
        json!({"pid": 22, "started": 2}),
    );
    let processes = json!({"processes": [["api", api], ["web", web]]});
    let node = std::thread::spawn(move || {
        let (last, version) = (
            json!({"last_step": 3}),
            json!({"version": "9.9.9 (abcdef0)"}),
        );
        for reply in [&last, &status, &processes, &version] {
            let (mut client, _) = listener.accept().unwrap();
            let mut lines = BufReader::new(client.try_clone().unwrap());
            lines.read_line(&mut String::new()).unwrap();
            writeln!(client, "{reply}").unwrap();
        }
    });
    let said = parsed(&works(&place, &["status", "--json"]));
    let of = |number: usize| said["mailboxes"][number].get("process");
    assert_eq!((of(0), of(1), of(2)), (Some(&api), None, Some(&web)));
    let machines = json!([
        {"name": "attic", "key": key(2), "connected": true},
        {"name": "nook", "key": key(3), "connected": false, "why": "it is asleep"},
    ]);
    assert_eq!(said["machines"], machines);
    assert_eq!(said["node_version"], "9.9.9 (abcdef0)");
    node.join().unwrap();
}

#[test]
fn status_says_which_version_the_node_is() {
    let place = Place::new();
    let mut web = Server::ready(&place, "/src/web");
    assert_eq!(web.name(), "web");
    let version = own_version(&place);
    assert!(version.starts_with(env!("CARGO_PKG_VERSION")), "{version}");
    let said = works(&place, &["status"]);
    assert!(
        said.starts_with(&format!("Node: bark {version}\nMachine: ")),
        "{said}"
    );
}

/// As everywhere else: the label, and the key only for a machine that is not paired any more.
#[test]
fn what_is_queued_names_the_machine_by_its_label() {
    let place = Place::new();
    place.folders.prepare().unwrap();
    let listener = UnixListener::bind(place.folders.socket()).unwrap();
    let key = |by: u8| bark_proto::SigningKey::from_bytes(&[by; 32]).machine_key();
    let queue = |to: &str, by| json!({"to": to, "to_machine": key(by), "messages": 2, "since": 0, "held_back": null});
    let status = json!({"status": {
        "machine": key(1), "log": null, "history": null, "link": null, "mailboxes": [],
        "queues": [queue("api", 1), queue("db", 2), queue("old", 3)],
        "machines": [{"label": "laptop", "key": key(2), "address": "192.0.2.7:7710",
            "is_connected": false, "why": null}],
    }});
    let node = std::thread::spawn(move || {
        for reply in [&status, &json!({"version": "9.9.9"})] {
            let (mut client, _) = listener.accept().unwrap();
            let mut lines = BufReader::new(client.try_clone().unwrap());
            lines.read_line(&mut String::new()).unwrap();
            writeln!(client, "{reply}").unwrap();
        }
    });
    let said = works(&place, &["status"]);
    let old = format!("  for old on machine {}: 2 messages, ", key(3));
    for line in [
        "  for api: 2 messages, ",
        "  for db@laptop: 2 messages, ",
        &old,
    ] {
        assert!(said.contains(line), "{line}\n{said}");
    }
    node.join().unwrap();
}

/// A program that tells machines by their key can place a queue: the label may change.
#[test]
fn what_is_queued_for_another_machine_has_the_key_of_that_machine() {
    let place = Place::new();
    place.folders.prepare().unwrap();
    let listener = UnixListener::bind(place.folders.socket()).unwrap();
    let key = |by: u8| bark_proto::SigningKey::from_bytes(&[by; 32]).machine_key();
    let queue = |to: &str, by| json!({"to": to, "to_machine": key(by), "messages": 2, "since": 0, "held_back": null});
    let status = json!({"status": {
        "machine": key(1), "log": null, "history": null, "link": null, "mailboxes": [],
        "queues": [queue("api", 1), queue("db", 2), queue("old", 3)],
        "machines": [{"label": "laptop", "key": key(2), "address": "192.0.2.7:7710",
            "is_connected": false, "why": null}],
    }});
    let node = std::thread::spawn(move || {
        let (last, processes) = (json!({"last_step": 3}), json!({"processes": []}));
        for reply in [&last, &status, &processes, &json!({"version": "9.9.9"})] {
            let (mut client, _) = listener.accept().unwrap();
            let mut lines = BufReader::new(client.try_clone().unwrap());
            lines.read_line(&mut String::new()).unwrap();
            writeln!(client, "{reply}").unwrap();
        }
    });
    let said = parsed(&works(&place, &["status", "--json"]));
    let since = "1970-01-01T00:00:00.000Z";
    let expected = json!([
        {"to": "api", "messages": 2, "since": since},
        {"to": "db@laptop", "to_machine": key(2), "messages": 2, "since": since},
        {"to": format!("old@{}", key(3)), "to_machine": key(3), "messages": 2, "since": since},
    ]);
    assert_eq!(said["queued"], expected);
    node.join().unwrap();
}

/// An update puts the new program in place, and the old node runs on.
#[test]
fn a_node_of_another_version_is_said_to_need_a_restart() {
    let place = Place::new();
    place.folders.prepare().unwrap();
    let own = bark_proto::SigningKey::from_bytes(&[1; 32]).machine_key();
    let status = json!({"status": {"machine": own, "queues": [], "log": null, "history": null,
        "link": null, "mailboxes": []}});
    let this = own_version(&place);
    let unknown = "not a request that this version of bark knows (column 9)";
    for (reply, expected) in [
        (json!({"version": "9.9.9"}), "bark 9.9.9, "),
        (json!({"failed": unknown}), "an older bark, "),
    ] {
        let _ = fs::remove_file(place.folders.socket());
        let listener = UnixListener::bind(place.folders.socket()).unwrap();
        let status = status.clone();
        let node = std::thread::spawn(move || {
            for reply in [&status, &reply] {
                let (mut client, _) = listener.accept().unwrap();
                let mut lines = BufReader::new(client.try_clone().unwrap());
                lines.read_line(&mut String::new()).unwrap();
                writeln!(client, "{reply}").unwrap();
            }
        });
        let said = works(&place, &["status"]);
        let line = said.lines().next().unwrap();
        assert_eq!(
            line,
            format!(
                "Node: {expected}and this command is bark {this}. `bark restart` starts this one."
            )
        );
        node.join().unwrap();
    }
}

/// It ended just then, or is too busy to answer. That says nothing about its version.
#[test]
fn a_node_that_does_not_say_its_version_is_not_called_older() {
    let place = Place::new();
    place.folders.prepare().unwrap();
    let own = bark_proto::SigningKey::from_bytes(&[1; 32]).machine_key();
    let status = json!({"status": {"machine": own, "queues": [], "log": null, "history": null,
        "link": null, "mailboxes": []}});
    for ends in [true, false] {
        let _ = fs::remove_file(place.folders.socket());
        let listener = UnixListener::bind(place.folders.socket()).unwrap();
        let (status, socket) = (status.clone(), place.folders.socket());
        let node = std::thread::spawn(move || {
            let (mut client, _) = listener.accept().unwrap();
            let mut lines = BufReader::new(client.try_clone().unwrap());
            lines.read_line(&mut String::new()).unwrap();
            if ends {
                fs::remove_file(socket).unwrap();
                writeln!(client, "{status}").unwrap();
                return;
            }
            writeln!(client, "{status}").unwrap();
            let (client, _) = listener.accept().unwrap();
            // Until the other side gives up.
            let mut lines = BufReader::new(client);
            while lines.read_line(&mut String::new()).unwrap() > 0 {}
        });
        let said = works(&place, &["status"]);
        assert!(said.starts_with("Machine: "), "{ends}: {said}");
        node.join().unwrap();
    }
}

/// It runs on until somebody restarts it. What it does not say is left out.
#[test]
fn an_older_node_still_gives_json() {
    let place = Place::new();
    place.folders.prepare().unwrap();
    let listener = UnixListener::bind(place.folders.socket()).unwrap();
    let own = bark_proto::SigningKey::from_bytes(&[1; 32]).machine_key();
    let id = "00000000-0000-4000-8000-000000000000";
    let status = json!({"status": {
        "machine": own, "queues": [], "log": null, "history": null, "link": null,
        "mailboxes": [[{"name": "web", "unread": 0, "waiting": 0}, "running"]],
    }});
    let log = json!({"log": [{"id": id, "from": "web", "from_machine": own, "to": "web",
        "to_machine": own, "bytes": 5, "steps": [[0, "queued"]], "behind": null}]});
    let node = std::thread::spawn(move || {
        let unknown = "not a request that this version of bark knows (column 11)";
        let unknown = json!({"failed": unknown});
        let of_status = [&unknown, &status, &unknown, &unknown, &unknown];
        for reply in of_status.into_iter().chain([&log, &status]) {
            let (mut client, _) = listener.accept().unwrap();
            let mut request = String::new();
            let mut lines = BufReader::new(client.try_clone().unwrap());
            lines.read_line(&mut request).unwrap();
            writeln!(client, "{reply}").unwrap();
        }
    });
    let said = parsed(&works(&place, &["status", "--json"]));
    let mailbox = json!({"name": "web", "state": "running", "unread": 0, "waiting": 0});
    assert_eq!(said["mailboxes"], json!([mailbox]));
    assert_eq!(said.get("last_step"), None);
    let said = parsed(&works(&place, &["log", "--json"]));
    let steps = json!([{"at": "1970-01-01T00:00:00.000Z", "step": "queued"}]);
    let message = json!({"id": id, "from": "web", "to": "web", "bytes": 5, "steps": steps});
    assert_eq!(said["messages"], json!([message]));
    node.join().unwrap();
}

/// Which agent program the last session of a mailbox was: for people by its name, for other programs in
/// bark's word for it, which is also in the name of the program `bark-<word>` that knows it. For a mailbox
/// without a session too. A mailbox whose session did not say it, or is of a program that bark does not
/// know, shows nothing.
#[test]
fn status_says_which_agent_program_each_mailbox_has() {
    let place = Place::new();
    let mut codex = Server::another(&place);
    let client = json!({"name": "codex-mcp-client", "version": "0.180.0"});
    codex.initialize_as(client, "2025-11-25");
    assert_eq!(codex.name(), "here");
    let mut other = Server::another(&place);
    other.initialize_as(
        json!({"name": "zebra-client", "version": "1"}),
        "2025-11-25",
    );
    assert_eq!(other.name(), "here-2");

    let mailboxes = |status: &str| -> Vec<String> {
        let lines = status.lines().skip_while(|line| *line != "Mailboxes:");
        let lines = lines.skip(1).take_while(|line| !line.is_empty());
        // Whether anything wakes them is another question, and the answer to that comes a moment later.
        let lines = lines.map(|line| line.trim_end_matches(", nothing wakes it"));
        lines.map(str::to_owned).collect()
    };
    let status = works(&place, &["status"]);
    assert_eq!(
        mailboxes(&status),
        ["  here (Codex): running", "  here-2: running"]
    );
    assert!(!status.contains("zebra"), "{status}");
    // Nor does the node write down what the other program called itself.
    let log = fs::read_to_string(place.folders.log()).unwrap();
    assert!(!log.contains("zebra"), "{log}");
    let agents = |status: &Value| -> Vec<(String, Value)> {
        let mailboxes = status["mailboxes"].as_array().unwrap().iter();
        mailboxes
            .map(|it| (it["name"].as_str().unwrap().to_owned(), it["agent"].clone()))
            .collect()
    };
    let said = works(&place, &["status", "--json"]);
    let expected = [
        ("here".to_owned(), json!("codex")),
        ("here-2".to_owned(), Value::Null),
    ];
    assert_eq!(agents(&parsed(&said)), expected);
    assert_eq!(said.matches("\"agent\"").count(), 1, "{said}");
    assert!(!said.contains("zebra"), "{said}");

    // Its session is gone. The mailbox still says what that was.
    codex.end();
    poll_until("the session of Codex has left", || {
        let status = works(&place, &["status"]);
        mailboxes(&status)[0] == "  here (Codex): closed"
    });
    let said = parsed(&works(&place, &["status", "--json"]));
    assert_eq!(agents(&said), expected);
    assert_eq!(said["mailboxes"][0]["state"], "away");
}

/// The node may be newer than this bark and know an agent program that this one has no name for. Its word
/// has bark's form, so that is shown as it is. A later bark may also say it in another form: then that
/// mailbox is shown without it, and all the others as they are.
#[test]
fn status_shows_the_word_of_an_agent_program_that_it_has_no_name_for() {
    let place = Place::new();
    place.folders.prepare().unwrap();
    let listener = UnixListener::bind(place.folders.socket()).unwrap();
    let key = bark_proto::SigningKey::from_bytes(&[1; 32]).machine_key();
    let load =
        |name: &str, agent: Value| json!({"name": name, "unread": 0, "waiting": 0, "agent": agent});
    let mailboxes = json!([
        [load("api", json!("agy")), "running"],
        [load("docs", json!("zed-9")), "away"],
        [load("shop", json!("Zed 9")), "running"],
        [load("tests", json!({"word": "zed", "since": 9})), "away"],
        [load("web", json!("claude")), "listening"],
        [{"name": "worker", "unread": 0, "waiting": 0}, "away"],
    ]);
    // It answers as long as the test runs.
    std::thread::spawn(move || {
        for client in listener.incoming() {
            let mut client = client.unwrap();
            let mut request = String::new();
            let mut lines = BufReader::new(client.try_clone().unwrap());
            lines.read_line(&mut request).unwrap();
            let reply = match request.trim() {
                "\"status\"" => json!({"status": {"machine": key, "queues": [], "log": null,
                    "history": null, "link": null, "mailboxes": mailboxes}}),
                "\"processes\"" => json!({"processes": []}),
                "{\"ended\":[]}" => json!({"ended": {"sessions": ["docs"], "messages": []}}),
                "\"version\"" => json!({"version": "9.9.9"}),
                _ => json!({"failed": "not a request that this version of bark knows (column 3)"}),
            };
            writeln!(client, "{reply}").unwrap();
        }
    });

    let status = works(&place, &["status"]);
    let lines = status.lines().skip_while(|line| *line != "Mailboxes:");
    let lines: Vec<_> = lines.skip(1).take_while(|line| !line.is_empty()).collect();
    let expected = [
        "  api (Antigravity): running",
        "  docs (zed-9): closed",
        "  shop: running",
        "  tests: not connected",
        "  web (Claude Code): a message wakes it",
        "  worker: not connected",
    ];
    assert_eq!(lines, expected, "{status}");
    // For other programs it stays the word.
    let said = parsed(&works(&place, &["status", "--json"]));
    let agents: Vec<_> = said["mailboxes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|it| &it["agent"])
        .collect();
    assert_eq!(
        agents,
        [
            &json!("agy"),
            &json!("zed-9"),
            &Value::Null,
            &Value::Null,
            &json!("claude"),
            &Value::Null
        ]
    );
}

/// Whoever chose the names of bark's folders, no code in them reaches the terminal: not from the status, and not
/// from what is wrong with a file or a folder.
#[test]
fn what_a_terminal_does_not_show_is_written_out_in_the_paths_of_bark() {
    let mut place = Place::new();
    let odd = place.folders.data.join("odd\u{1b}[2J");
    let (data, config) = (odd.join("data"), odd.join("config"));
    for folder in [&odd, &data, &config] {
        fs::create_dir_all(folder).unwrap();
        fs::set_permissions(folder, fs::Permissions::from_mode(0o700)).unwrap();
    }
    // Its own from here on: by them it finds its node again, to end it.
    (place.folders.data, place.folders.config) = (data.clone(), config.clone());
    let says = |args: &[&str]| {
        let ran = bark(&place, args);
        let said = String::from_utf8([ran.stdout, ran.stderr].concat()).unwrap();
        assert!(!said.contains('\u{1b}'), "{args:?}: {said:?}");
        said
    };
    let holds = |said: &str, text: &str| assert!(said.contains(text), "{text}: {said}");
    says(&["start-node"]);
    let log = r"/odd\u{1b}[2J/data/node.log'";
    let status = says(&["status"]);
    holds(&status, "Log of the node: '/");
    holds(&status, log);
    place.kill();
    let status = says(&["status"]);
    holds(&status, "The log of the last one: '/");
    holds(&status, log);

    // One that others can read is not used.
    fs::set_permissions(place.folders.log(), fs::Permissions::from_mode(0o644)).unwrap();
    says(&["start-node"]);
    let status = says(&["status"]);
    holds(&status, "The node has no log: /");
    holds(&status, r"/odd\u{1b}[2J/data/node.log: ");
    place.kill();

    // What is wrong with the file repeats what it holds.
    fs::write(config.join("config.toml"), "zebra = \u{1b}[2J").unwrap();
    let wrong = says(&["node"]);
    holds(&wrong, r"/odd\u{1b}[2J/config/config.toml':");
    holds(&wrong, "\n    1 | zebra = \\u{1b}[2J\n");
    fs::remove_file(config.join("config.toml")).unwrap();
    fs::set_permissions(&data, fs::Permissions::from_mode(0o770)).unwrap();
    let open = says(&["node"]);
    holds(&open, "other users can write to '/");
    holds(&open, r"/odd\u{1b}[2J/data'");
}
