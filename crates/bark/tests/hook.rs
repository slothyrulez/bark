//! `bark hook` as Claude Code runs it. Here this test stands for Claude Code: it starts the MCP
//! server and the hooks.

mod place;
mod server;

use std::fs;
use std::io::Write as _;
use std::os::unix::net::UnixListener;
use std::os::unix::process::CommandExt as _;
use std::path::PathBuf;
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

use bark_testkit::process;
use bark_testkit::wait::{DEADLINE, poll_for, poll_until, poll_until_for};
use place::{BARK, Place};
use rustix::process::{Signal, kill_process};
use serde_json::{Value, json};
use server::{Other, Server, only_runs, test_of};

fn hook(place: &Place, what: &str) -> Command {
    place::extension("claude");
    let mut command = Command::new(BARK);
    command
        .args(["hook", what])
        .envs(place.environment())
        .env("CLAUDE_CODE_ENTRYPOINT", "cli")
        .env_remove("CLAUDE_CODE_SESSION_ID")
        .env_remove("CLAUDE_JOB_DIR")
        .env("CLAUDE_CONFIG_DIR", claude_folder(place))
        .env("CLAUDE_PID", std::process::id().to_string())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    command
}

/// Where Claude Code keeps its own files.
fn claude_folder(place: &Place) -> PathBuf {
    place.folders.data.with_file_name("claude")
}

/// Its exit code, and what it wrote to stdout and to stderr.
fn said(output: Output) -> (Option<i32>, String, String) {
    let text = |bytes| String::from_utf8(bytes).unwrap();
    (
        output.status.code(),
        text(output.stdout),
        text(output.stderr),
    )
}

fn end(hook: Child) -> (Option<i32>, String, String) {
    said(process::output(hook))
}

#[test]
fn d21_a_message_ends_the_hook_which_starts_a_turn() {
    let place = Place::new();
    let mut web = Server::ready(&place, "/src/web");
    assert_eq!(web.name(), "web");
    let mut api = Other::new(&place);
    let waits = hook(&place, "wait").spawn().unwrap();
    api.until_web_listens();
    api.send("SECRET");
    let expected = "bark: 1 new from session api. The tool `inbox` lists them.\n";
    assert_eq!(end(waits), (Some(2), String::new(), expected.into()));
}

#[test]
fn a_test_wakes_an_idle_session_and_leaves_nothing() {
    let place = Place::new();
    let mut web = Server::ready(&place, "/src/web");
    assert_eq!(web.name(), "web");
    let mut api = Other::new(&place);
    let waits = hook(&place, "wait").spawn().unwrap();
    api.until_web_listens();
    let expected = "web heard the test. It should say so in its own terminal now.\n";
    let tested = said(process::run(&mut test_of(&place, "web")));
    assert_eq!(tested, (Some(0), expected.into(), String::new()));
    let expected = "bark: a test. Somebody ran `bark test` on this machine to see whether bark can wake \
        you, and it can. Tell your user in one sentence. There is nothing else to do.\n";
    assert_eq!(end(waits), (Some(2), String::new(), expected.into()));
    let log = process::run(Command::new(BARK).arg("log").envs(place.environment()));
    assert_eq!(said(log).1, "There are no messages.\n");
}

#[test]
fn a_test_says_why_a_session_cannot_be_woken() {
    let place = Place::new();
    let test = |name| said(process::run(&mut test_of(&place, name)));
    let why = |name| {
        let (code, stdout, stderr) = test(name);
        assert_eq!((code, stdout.as_str()), (Some(1), ""), "{stderr}");
        stderr
    };
    assert!(why("web").contains("the node is not running"));
    assert!(place.nodes().is_empty(), "it starts none");
    let mut web = Server::ready(&place, "/src/web");
    assert_eq!(web.name(), "web");
    let api = Other::new(&place);
    assert!(why("web").contains("web runs, but nothing waits to wake it"));
    assert!(why("wep").contains("no session has the name wep"));
    drop(api);
    poll_until("api is gone", || why("api").contains("api is closed"));
}

/// Such as one of an older bark, which does not know what a test is.
#[test]
fn a_test_counts_only_when_the_hook_has_heard_it() {
    let place = Place::new();
    let mut web = Server::ready(&place, "/src/web");
    assert_eq!(web.name(), "web");
    let mut api = Other::new(&place);
    for is_killed in [false, true] {
        // In a process group of its own: a Mac may send a hangup to the whole group of a stopped process.
        let mut deaf = hook(&place, "wait").process_group(0).spawn().unwrap();
        api.until_web_listens();
        let pid = rustix::process::Pid::from_child(&deaf);
        kill_process(pid, Signal::STOP).unwrap();
        let began = Instant::now();
        let test = test_of(&place, "web").spawn().unwrap();
        if is_killed {
            std::thread::sleep(Duration::from_millis(300));
            deaf.kill().unwrap();
        }
        let (code, _, stderr) = said(process::output(test));
        assert_eq!(code, Some(1));
        assert!(
            stderr.contains("nobody said in time that web heard the test"),
            "{stderr}"
        );
        assert_eq!(began.elapsed() < Duration::from_secs(3), is_killed);
        deaf.kill().unwrap();
        deaf.wait().unwrap();
    }
}

#[test]
fn a_test_says_that_the_node_is_too_old_for_it() {
    let place = Place::new();
    place.folders.prepare().unwrap();
    let listener = UnixListener::bind(place.folders.socket()).unwrap();
    let node = std::thread::spawn(move || {
        use std::io::{BufRead, BufReader, Write};
        let (mut client, _) = listener.accept().unwrap();
        let mut lines = BufReader::new(client.try_clone().unwrap());
        lines.read_line(&mut String::new()).unwrap();
        let unknown = "not a request that this version of bark knows (column 9)";
        writeln!(client, "{}", json!({"failed": unknown})).unwrap();
    });
    let (code, _, stderr) = said(process::run(&mut test_of(&place, "web")));
    assert_eq!(code, Some(1));
    assert!(stderr.contains("the node is an older bark"), "{stderr}");
    node.join().unwrap();
}

/// The message and the end of the hook wait for the node together. The message must not count as
/// announced, because nobody heard it.
#[test]
fn d21_a_hook_that_goes_just_then_leaves_it_for_the_next_one() {
    let place = Place::new();
    let mut web = Server::ready(&place, "/src/web");
    assert_eq!(web.name(), "web");
    let mut api = Other::new(&place);
    let mut gone = hook(&place, "wait").spawn().unwrap();
    api.until_web_listens();
    let node = place.the_node();
    kill_process(node, Signal::STOP).unwrap();
    api.0.write(
        r#"{"jsonrpc":"2.0","id":901,"method":"tools/call",
            "params":{"name":"send","arguments":{"to":"web","text":"hello"}}}"#
            .replace('\n', "")
            .as_str(),
    );
    std::thread::sleep(Duration::from_millis(300));
    gone.kill().unwrap();
    gone.wait().unwrap();
    kill_process(node, Signal::CONT).unwrap();
    let sent = api.0.line();
    assert!(sent.contains("web: delivered"), "{sent}");
    let next = hook(&place, "wait").spawn().unwrap();
    assert_eq!(end(next).0, Some(2));
}

/// Claude Code stops starting turns when they come too fast, and then says nothing until its user
/// writes. What comes in between is not lost.
#[test]
fn it_wakes_a_session_only_every_few_seconds() {
    let place = Place::new();
    let mut web = Server::ready(&place, "/src/web");
    assert_eq!(web.name(), "web");
    let mut api = Other::new(&place);
    let first = hook(&place, "wait").spawn().unwrap();
    api.until_web_listens();
    api.send("1");
    assert_eq!(end(first).0, Some(2));
    let woken = Instant::now();
    let second = hook(&place, "wait").spawn().unwrap();
    api.until_web_listens();
    api.send("2");
    api.send("3");
    let expected = "bark: 2 new from session api (2). The tool `inbox` lists them.\n";
    assert_eq!(end(second), (Some(2), String::new(), expected.into()));
    // bark waits three seconds. With two or less between two turns Claude Code went deaf, with two and a
    // half all came through: that is the border. The clock here starts when the test has seen the first
    // hook end, which is late on a busy computer.
    assert!(woken.elapsed() > Duration::from_millis(2500));
}

/// Its session would stay deaf when the reason is gone.
#[test]
fn a_node_that_cannot_start_does_not_end_the_hook() {
    let place = Place::new();
    place.folders.prepare().unwrap();
    let config = place.folders.config.join("config.toml");
    fs::write(&config, "no_such_key = 1\n").unwrap();
    let mut web = Server::ready(&place, "/src/web");
    let said = web.fails("who", json!({}));
    assert!(said.contains("no_such_key"), "{said}");
    let mut waits = hook(&place, "wait").spawn().unwrap();
    // Time for its first try.
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(waits.try_wait().unwrap(), None);
    fs::remove_file(&config).unwrap();
    assert_eq!(web.name(), "web");
    let mut api = Other::new(&place);
    api.until_web_listens();
    api.send("hello");
    assert_eq!(end(waits).0, Some(2));
}

/// The MCP server and the hook both come back to the node by themselves. The agent does nothing.
#[test]
fn an_idle_session_is_woken_after_the_node_was_killed_too() {
    let place = Place::new();
    let mut web = Server::ready(&place, "/src/web");
    assert_eq!(web.name(), "web");
    let mut api = Other::new(&place);
    let waits = hook(&place, "wait").spawn().unwrap();
    api.until_web_listens();
    place.kill();
    api.until_web_listens();
    api.send("hello");
    assert_eq!(end(waits).0, Some(2));
    place.the_node();
}

#[test]
fn a_newer_hook_ends_the_older_one_without_a_turn() {
    let place = Place::new();
    let mut web = Server::ready(&place, "/src/web");
    assert_eq!(web.name(), "web");
    let mut api = Other::new(&place);
    let old = hook(&place, "wait").spawn().unwrap();
    api.until_web_listens();
    let new = hook(&place, "wait").spawn().unwrap();
    assert_eq!(end(old), (Some(0), String::new(), String::new()));
    api.send("hello");
    assert_eq!(end(new).0, Some(2));
}

/// `claude -p` waits for its hooks before it ends.
#[test]
fn it_waits_only_in_a_session_that_somebody_uses() {
    let place = Place::new();
    for entry in [Some("sdk-cli"), Some("claude-vscode"), None] {
        let mut hook = hook(&place, "wait");
        match entry {
            Some(entry) => hook.env("CLAUDE_CODE_ENTRYPOINT", entry),
            None => hook.env_remove("CLAUDE_CODE_ENTRYPOINT"),
        };
        let output = process::run(&mut hook);
        assert_eq!(said(output), (Some(0), String::new(), String::new()));
    }
    assert!(place.nodes().is_empty(), "nor does it start anything");
}

/// Claude Code starts the server of a session and may take its time before it says anything to it. The
/// session has its mailbox from the start: a message wakes it, a message to everybody reaches it, and its
/// prompt hears of mail.
#[test]
fn a_session_can_be_reached_before_the_handshake_of_its_server() {
    let place = Place::new();
    let started = Instant::now();
    // Started, and nothing said to it.
    let _web = Server::start(&place, "/src/web");
    let mut api = Other::new(&place);
    let waits = hook(&place, "wait").spawn().unwrap();
    let soon = Duration::from_secs(4).saturating_sub(started.elapsed());
    poll_until_for("web has a hook, before any handshake", soon, || {
        let who = api.0.works("who", json!({}));
        who.contains("Your message wakes: web.")
    });
    // A node that has just started sends nothing to everybody for some seconds, and says so.
    let mut to_all = String::new();
    poll_until_for("the node has settled", process::LIMIT, || {
        let (said, failed) = api.0.call("send", json!({"to": "*", "text": "SECRET"}));
        to_all = said;
        !failed
    });
    assert!(to_all.contains("web: delivered"), "{to_all}");
    let (code, unread, _) = said(process::run(&mut hook(&place, "unread")));
    assert_eq!(code, Some(0));
    assert!(unread.contains("1 unread from session api"), "{unread}");
    api.send("SECRET");
    let (code, _, news) = end(waits);
    assert_eq!(code, Some(2));
    assert!(news.contains("from session api"), "{news}");
}

#[test]
fn before_a_prompt_it_says_how_much_is_unread() {
    let place = Place::new();
    let unread = || said(process::run(&mut hook(&place, "unread")));
    let nothing = (Some(0), String::new(), String::new());
    assert_eq!(unread(), nothing);
    assert!(place.nodes().is_empty(), "it starts nothing");
    let mut web = Server::ready(&place, "/src/web");
    assert_eq!(web.name(), "web");
    assert_eq!(unread(), nothing);
    let mut api = Other::new(&place);
    api.send("SECRET");
    api.send("SECRET");
    web.fails("send", json!({"to": "nobody", "text": "1"}));
    let expected = "bark: 2 unread from session api (2). The tool `inbox` lists them.\n";
    for _ in 0..2 {
        assert_eq!(unread(), (Some(0), expected.into(), String::new()));
    }
    let ids: Vec<_> = {
        let read = web.inbox();
        let messages = read["messages"].as_array().unwrap().iter();
        messages.map(|message| message["id"].clone()).collect()
    };
    let expected = "bark: 2 listed before, not acknowledged. If you do not know them, the tool `inbox` \
        lists them again.\n";
    assert_eq!(unread(), (Some(0), expected.into(), String::new()));
    // The next session of this folder gets the same mailbox, and knows nothing of all this.
    drop(web);
    poll_until("web is gone", || {
        api.0.works("who", json!({})).contains("Not connected now")
    });
    let mut web = Server::ready(&place, "/src/web");
    assert_eq!(web.name(), "web");
    assert_eq!(unread(), (Some(0), expected.into(), String::new()));
    api.send("SECRET");
    let expected = "bark: 1 unread from session api, 2 listed before, not acknowledged. \
        The tool `inbox` lists them.\n";
    assert_eq!(unread(), (Some(0), expected.into(), String::new()));
    let last = web.inbox()["messages"][2]["id"].clone();
    web.works("ack", json!({"ids": [ids[0], ids[1], last]}));
    assert_eq!(unread(), nothing);
}

/// The node lists the message, but the agent never sees that list.
#[test]
fn d07_a_cancelled_inbox_is_mentioned_at_the_next_prompt() {
    let place = Place::new();
    let mut web = Server::ready(&place, "/src/web");
    assert_eq!(web.name(), "web");
    Other::new(&place).send("hello");
    let node = place.the_node();
    kill_process(node, Signal::STOP).unwrap();
    web.write(r#"{"jsonrpc":"2.0","id":901,"method":"tools/call","params":{"name":"inbox"}}"#);
    web.ask("ping", json!({}));
    // It has read the call, and now passes it on. It is with the node when it is cancelled.
    std::thread::sleep(Duration::from_millis(300));
    web.write(r#"{"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":901}}"#);
    web.ask("ping", json!({}));
    kill_process(node, Signal::CONT).unwrap();
    assert_eq!(web.name(), "web");
    // So the line must not say that there is nothing new.
    let expected = "bark: 1 listed before, not acknowledged. If you do not know it, the tool `inbox` lists \
        it again.\n";
    let said = said(process::run(&mut hook(&place, "unread")));
    assert_eq!(said, (Some(0), expected.into(), String::new()));
    assert_eq!(web.inbox()["messages"][0]["text"], "hello");
}

/// They may have been read, so it must not say that they were not delivered.
#[test]
fn before_a_prompt_it_says_what_ended_without_an_acknowledgement() {
    let place = Place::new();
    place.folders.prepare().unwrap();
    let config = place.folders.config.join("config.toml");
    fs::write(config, "message_ttl = \"1s\"\n").unwrap();
    let mut web = Server::ready(&place, "/src/web");
    assert_eq!(web.name(), "web");
    let mut api = Other::new(&place);
    web.works("send", json!({"to": "api", "text": "hello"}));
    let expected = "bark: 1 of yours ended without an acknowledgement. \
        The tool `inbox` lists them.\n";
    poll_until("the message has expired", || {
        // The first makes the node look at the mailbox, and the second tell the sender.
        api.0.inbox();
        let id = "00000000-0000-4000-8000-000000000000";
        api.0.call("ack", json!({"ids": [id]}));
        said(process::run(&mut hook(&place, "unread"))).1 == expected
    });
}

/// It would hold up the prompt. Nor does it say that something failed: often the computer is only busy,
/// and the mail is there at the next prompt.
#[test]
fn a_node_that_does_not_answer_holds_up_no_prompt() {
    let place = Place::new();
    place.folders.prepare().unwrap();
    let _silent = UnixListener::bind(place.folders.socket()).unwrap();
    let started = Instant::now();
    let nothing = (Some(0), String::new(), String::new());
    assert_eq!(said(process::run(&mut hook(&place, "unread"))), nothing);
    assert!(started.elapsed() < Duration::from_secs(4));
}

/// From the hook of a prompt, 2 means that the prompt is rejected.
#[test]
fn whatever_is_wrong_it_never_rejects_a_prompt() {
    let place = Place::new();
    let run = |mut command: Command| said(process::run(&mut command)).0;
    assert_eq!(run(hook(&place, "no-such-hook")), Some(1));
    let mut unread = hook(&place, "unread");
    unread.env_remove("CLAUDE_PID");
    assert_eq!(run(unread), Some(1));
    let mut web = Server::ready(&place, "/src/web");
    web.name();
    // Not the session that started it.
    for what in ["unread", "wait"] {
        let mut foreign = hook(&place, what);
        foreign.env("CLAUDE_PID", web.child.id().to_string());
        assert_eq!(run(foreign), Some(1), "{what}");
    }
}

/// As if the user, or an agent through its shell, had paired this machine while the node was off.
#[tokio::test]
async fn before_a_prompt_it_says_that_a_machine_was_paired() {
    use bark_proto::SigningKey;
    use bark_store::{Partner, Store};
    let place = Place::new();
    place.folders.prepare().unwrap();
    let key = bark_node::store_key(&place.folders, None).unwrap();
    let own = bark_node::signing_key(&place.folders, None).unwrap();
    let mut store = Store::open(&place.folders.database(), &key).await.unwrap();
    place::enter_here(&mut store).await;
    let partner = |machine: u8| Partner {
        machine: SigningKey::from_bytes(&[machine; 32]).machine_key(),
        link: [machine; 32],
        address: "192.0.2.7:7710".parse().unwrap(),
    };
    let own = own.machine_key();
    for (label, machine) in [("nook", 2), ("nano", 3)] {
        store
            .pair(&own, &label.parse().unwrap(), &partner(machine))
            .await
            .unwrap();
    }
    store.unpair(&"nano".parse().unwrap()).await.unwrap();
    store.close().await.unwrap();

    let mut web = Server::ready(&place, "/src/web");
    assert_eq!(web.name(), "web");
    let unread = || said(process::run(&mut hook(&place, "unread")));
    let expected = "bark: 2 new pairings (nook, nano), 1 ended pairing (nano). \
        The tool `inbox` lists them.\n";
    assert_eq!(unread(), (Some(0), expected.into(), String::new()));
    // Once is enough: it is no mail. The inbox still has them.
    assert_eq!(unread(), (Some(0), String::new(), String::new()));
    assert_eq!(web.inbox()["pairings"].as_array().unwrap().len(), 3);
    assert_eq!(unread(), (Some(0), String::new(), String::new()));
}

/// A session of `/src/web` that goes on with that conversation, as after `claude --resume`.
fn resumed(place: &Place, conversation: &str) -> Server {
    Server::of_this_window(place, "/src/web", "cli", conversation)
}

/// `claude --continue`: its MCP server is told a conversation that nobody has. The hook is there first, knows the
/// right one, and wakes the session for the mail that waits there.
#[test]
fn a_session_whose_hook_knows_better_gets_the_mailbox_of_that_conversation() {
    let place = Place::new();
    let mut one = Server::of_another_window(&place, "/src/web", "cli", "one");
    assert_eq!(one.name(), "web");
    let mut api = Other::new(&place);
    api.send("for the first");
    one.end();
    let waits = hook(&place, "wait")
        .env("CLAUDE_CODE_SESSION_ID", "one")
        .spawn()
        .unwrap();
    std::thread::sleep(Duration::from_millis(300));
    let mut web = resumed(&place, "wrong");
    assert_eq!(web.name(), "web");
    assert_eq!(end(waits).0, Some(2));
    assert_eq!(web.inbox()["messages"].as_array().unwrap().len(), 1);
}

#[test]
fn a_resumed_session_finds_its_mailbox_also_after_a_clear() {
    let place = Place::new();
    let mut one = resumed(&place, "one");
    assert_eq!(one.name(), "web");
    let mut two = resumed(&place, "two");
    assert_eq!(two.name(), "web-2");
    let mut api = Other::new(&place);
    let mut waits = hook(&place, "wait")
        .env("CLAUDE_CODE_SESSION_ID", "cleared")
        .spawn()
        .unwrap();
    poll_until("web-2 has a hook", || {
        let who = api.0.works("who", json!({}));
        who.contains("Your message wakes: web-2.")
    });
    waits.kill().unwrap();
    waits.wait().unwrap();
    one.end();
    two.end();
    // Other programs can tell whose mailbox it is while nobody is there.
    let mailboxes = mailboxes(&place);
    let had: Vec<_> = mailboxes
        .iter()
        .map(|it| (&it["name"], it.get("session")))
        .collect();
    let (one, two) = (json!("one"), json!("cleared"));
    let expected = [
        (json!("api"), None),
        (json!("web"), Some(&one)),
        (json!("web-2"), Some(&two)),
    ];
    assert_eq!(
        had,
        expected.each_ref().map(|(name, session)| (name, *session))
    );
    let mut two = resumed(&place, "cleared");
    assert_eq!(two.name(), "web-2");
    let mut one = resumed(&place, "one");
    assert_eq!(one.name(), "web");
}

/// As other programs see them.
fn mailboxes(place: &Place) -> Vec<Value> {
    let mut status = Command::new(BARK);
    status.args(["status", "--json"]).envs(place.environment());
    let status: Value = serde_json::from_slice(&process::run(&mut status).stdout).unwrap();
    status["mailboxes"].as_array().unwrap().clone()
}

/// The mailboxes whose session runs, each with its conversation.
fn running(place: &Place) -> Vec<(String, Option<String>)> {
    let text = |value: &Value| value.as_str().map(str::to_owned);
    mailboxes(place)
        .iter()
        .filter(|it| it["state"] != "away")
        .map(|it| (text(&it["name"]).unwrap(), text(&it["session"])))
        .collect()
}

/// The hook of this window names the conversation that it has now, and its session is in that mailbox.
fn has_now(place: &Place, name: &str, conversation: &str) {
    let mut waits = hook(place, "wait")
        .env("CLAUDE_CODE_SESSION_ID", conversation)
        .spawn()
        .unwrap();
    let expected = (name.to_owned(), Some(conversation.to_owned()));
    // The server may have said the same before. The hook has been heard when it waits, or was told of mail.
    let mut told = None;
    poll_until("the node knows the conversation", || {
        told = waits.try_wait().unwrap();
        running(place).contains(&expected) && (told.is_some() || is_listening(place, name))
    });
    if let Some(told) = told {
        return assert_eq!(told.code(), Some(2), "there is mail");
    }
    waits.kill().unwrap();
    waits.wait().unwrap();
    // Or the next one would seem to wait already.
    poll_until("the node knows that the hook is gone", || {
        !is_listening(place, name)
    });
}

fn is_listening(place: &Place, name: &str) -> bool {
    let mailboxes = mailboxes(place);
    let mut its = mailboxes.iter().filter(|it| it["name"] == name);
    its.any(|it| it["state"] == "listening")
}

/// Its server says what it was started with, and in the middle of a turn no hook waits that knows better. Whoever
/// opens that conversation in another window must not get its mailbox.
#[test]
fn a_server_that_starts_again_stays_where_the_last_hook_of_its_window_said() {
    let place = Place::new();
    let mut other = Server::of_another_window(&place, "/src/web", "cli", "older");
    assert_eq!(other.name(), "web");
    other.end();
    let mut web = resumed(&place, "first");
    assert_eq!(web.name(), "web-2");
    has_now(&place, "web-2", "first");
    has_now(&place, "web", "older");
    for _ in 0..2 {
        web.end();
        web = resumed(&place, "first");
        assert_eq!(web.name(), "web");
        let mut other = Server::of_another_window(&place, "/src/web", "cli", "older");
        assert_ne!(other.name(), "web", "the first window is still there");
        other.end();
    }
    // That it was started with this one does not mean that it is there.
    has_now(&place, "web-2", "first");
}

/// Somebody changes between two conversations in one window, and its server always says the first. Each mailbox keeps
/// its mail, and the session is in the one whose conversation it has.
#[test]
fn a_window_that_changes_between_two_conversations_leaves_no_mail_behind() {
    let place = Place::new();
    let mut other = Server::of_another_window(&place, "/src/web", "cli", "older");
    assert_eq!(other.name(), "web");
    other.end();
    let mut web = resumed(&place, "first");
    assert_eq!(web.name(), "web-2");
    has_now(&place, "web-2", "first");
    let mut api = Other::new(&place);
    for to in ["web", "web-2"] {
        api.0
            .works("send", json!({"to": to, "text": format!("for {to}")}));
    }
    for (name, conversation) in [("web", "older"), ("web-2", "first")].repeat(2) {
        has_now(&place, name, conversation);
        for _ in 0..2 {
            assert_eq!(web.name(), name);
            let inbox = web.inbox();
            let messages = inbox["messages"].as_array().unwrap();
            assert_eq!(messages.len(), 1, "{inbox}");
            assert_eq!(messages[0]["text"], format!("for {name}"));
            web.end();
            web = resumed(&place, "first");
        }
    }
    let who = api.0.works("who", json!({}));
    assert!(!who.contains("web-3"), "{who}");
}

/// Its hook would have said it at the next prompt, but the node forgot that when it was started again. Without a
/// word the agent goes on under a name that it does not know.
#[test]
fn a_session_hears_its_new_name_also_if_the_node_starts_again_before_that() {
    let place = Place::new();
    let mut one = Server::of_another_window(&place, "/src/web", "cli", "one");
    assert_eq!(one.name(), "web");
    let mut two = resumed(&place, "two");
    assert_eq!(two.name(), "web-2");
    has_now(&place, "web-2", "two");
    // With other words for that, the wait below would wait for nothing.
    only_runs(&mut two, "web");
    one.end();
    poll_until("the session of web is gone", || {
        !two.works("who", json!({}))
            .contains("Running, sees a message later: web.")
    });
    has_now(&place, "web", "one");
    place.kill();
    let mut inbox = || {
        let call = json!({"name": "inbox", "arguments": {}});
        two.ask("tools/call", call)["result"]["content"].to_string()
    };
    let first = inbox();
    assert!(first.contains("bark: you are web now."), "{first}");
    let second = inbox();
    assert!(!second.contains("bark: you are"), "only once: {second}");
    // The server says what it was started with, and its hook has said a newer one.
    let has = running(&place);
    assert!(has.contains(&("web".into(), Some("one".into()))), "{has:?}");
}

/// This hook, as Claude Code runs it in a session with this title.
fn titled(place: &Place, what: &str, title: &str) -> Child {
    let input = json!({"session_id": "1", "session_title": title, "prompt": "SECRET"});
    let mut command = hook(place, what);
    let command = command.env("CLAUDE_CODE_SESSION_ID", "1");
    let mut child = command.stdin(Stdio::piped()).spawn().unwrap();
    let mut stdin = child.stdin.take().unwrap();
    stdin.write_all(input.to_string().as_bytes()).unwrap();
    child
}

/// What the hook before a prompt says in a session with this title.
fn prompt(place: &Place, title: &str) -> String {
    let (code, out, error) = end(titled(place, "unread", title));
    assert_eq!((code, error.as_str()), (Some(0), ""));
    out
}

#[test]
fn a_session_gets_the_name_that_it_has_in_claude_code() {
    let place = Place::new();
    let mut web = Server::ready(&place, "/src/web");
    assert_eq!(web.name(), "web");
    let expected = "bark: you are fix-the-login now, after the name of your session.\n";
    assert_eq!(prompt(&place, "Fix the login!"), expected);
    assert_eq!(prompt(&place, "Fix the login!"), "", "only once");
    assert_eq!(web.name(), "fix-the-login");
    for nothing in ["", "日本", "Claude", "user"] {
        assert_eq!(prompt(&place, nothing), "", "{nothing}");
    }
    assert!(prompt(&place, "front").contains("you are front now"));
    // The node forgets who is there, and the MCP server knows only the first name.
    place.kill();
    assert_eq!(web.name(), "front");
    web.works("rename", json!({"name": "mine"}));
    assert_eq!(prompt(&place, "front"), "", "it chose another");
    assert_eq!(web.name(), "mine");
}

/// Until `api` could wake a session with this name.
fn until_known(api: &mut Other, name: &str) {
    let expected = format!("Your message wakes: {name}.");
    poll_until(&expected, || {
        api.0.works("who", json!({})).contains(&expected)
    });
}

/// Nobody has to prompt it before others can write to it by the name that its user sees.
#[test]
fn a_session_that_is_started_with_a_name_has_it_before_any_prompt() {
    let place = Place::new();
    let mut api = Other::new(&place);
    // The hook is there before the mailbox.
    let waits = titled(&place, "wait", "Fix the login!");
    std::thread::sleep(Duration::from_millis(300));
    let mut web = Server::ready(&place, "/src/web");
    until_known(&mut api, "fix-the-login");
    assert_eq!(web.name(), "fix-the-login");
    let expected = "bark: you are fix-the-login now, after the name of your session.\n";
    assert_eq!(prompt(&place, "Fix the login!"), expected);
    assert_eq!(prompt(&place, "Fix the login!"), "", "only once");
    let to = json!({"to": "fix-the-login", "text": "SECRET"});
    let (sent, failed) = api.0.call("send", to);
    assert!(!failed, "{sent}");
    let expected = "bark: 1 new from session api. The tool `inbox` lists them.\n";
    assert_eq!(end(waits), (Some(2), String::new(), expected.into()));
}

/// What Claude Code 2.1.358 was seen to write about a session with this title that somebody chose, in the conversation "1".
fn its_file(title: &str) -> Value {
    json!({
        "pid": std::process::id(), "sessionId": "1", "cwd": "/src/web", "kind": "interactive",
        "name": title, "nameSource": "user", "nameSince": 1_798_459_784_261_u64, "status": "idle",
    })
}

/// Nobody could tell then which conversation has that title.
#[test]
fn a_hook_that_gets_no_conversation_leaves_the_title_to_the_next_prompt() {
    let place = Place::new();
    let mut api = Other::new(&place);
    let mut web = Server::ready(&place, "/src/web");
    let mut waits = hook(&place, "wait");
    let mut waits = waits.stdin(Stdio::piped()).spawn().unwrap();
    let mut stdin = waits.stdin.take().unwrap();
    writeln!(stdin, "{}", json!({"session_title": "front"})).unwrap();
    drop(stdin);
    api.until_web_listens();
    // More than it takes with a conversation.
    std::thread::sleep(Duration::from_secs(1));
    assert_eq!(web.name(), "web");
    assert!(prompt(&place, "front").contains("you are front now"));
    let to = json!({"to": "front", "text": "SECRET"});
    api.0.works("send", to);
    assert_eq!(end(waits).0, Some(2));
}

/// Writes that file, in one step.
fn writes(place: &Place, text: &str) {
    let folder = claude_folder(place).join("sessions");
    fs::create_dir_all(&folder).unwrap();
    fs::write(folder.join("new"), text).unwrap();
    let its = folder.join(format!("{}.json", std::process::id()));
    fs::rename(folder.join("new"), its).unwrap();
}

fn waits_in(place: &Place, conversation: &str) -> Child {
    let mut waits = hook(place, "wait");
    let waits = waits.env("CLAUDE_CODE_SESSION_ID", conversation);
    waits.spawn().unwrap()
}

/// After a `/rename`, or a name given to a session in the background, no hook runs before the next prompt.
#[test]
fn a_session_that_is_named_while_it_is_idle_has_that_name_soon() {
    let place = Place::new();
    let mut api = Other::new(&place);
    let mut web = Server::ready(&place, "/src/web");
    let waits = waits_in(&place, "1");
    api.until_web_listens();
    writes(&place, &its_file("Alpha").to_string());
    until_known(&mut api, "alpha");
    // As one is named that was started with a name in the background.
    let mut beta = its_file("beta");
    beta["nameSource"] = "peer".into();
    writes(&place, &beta.to_string());
    until_known(&mut api, "beta");
    let expected = "bark: you are beta now, after the name of your session.\n";
    assert_eq!(prompt(&place, "beta"), expected);
    // One that it chose itself stays.
    web.works("rename", json!({"name": "mine"}));
    writes(&place, &its_file("gamma").to_string());
    std::thread::sleep(Duration::from_millis(2500));
    assert_eq!(web.name(), "mine");
    api.0.works("send", json!({"to": "mine", "text": "SECRET"}));
    assert_eq!(end(waits).0, Some(2));
}

/// The hook before a prompt may get no title, or one that nothing can be named after. The conversation is the same one.
#[test]
fn a_session_hears_a_new_name_also_at_a_prompt_that_brings_no_title() {
    for title in [None, Some("日本")] {
        let place = Place::new();
        let mut api = Other::new(&place);
        let mut web = Server::ready(&place, "/src/web");
        assert_eq!(web.name(), "web");
        writes(&place, &its_file("Alpha").to_string());
        let mut waits = waits_in(&place, "1");
        until_known(&mut api, "alpha");
        let says = || match title {
            Some(title) => prompt(&place, title),
            None => said(process::run(&mut hook(&place, "unread"))).1,
        };
        assert_eq!(says(), "bark: you are alpha now.\n", "{title:?}");
        assert_eq!(says(), "", "once");
        waits.kill().unwrap();
        waits.wait().unwrap();
    }
}

/// Nobody describes that file, so it may look different after an update of Claude Code. And bark uses no name that Claude
/// Code made up: the hook before a prompt would not get it either.
#[test]
fn a_file_of_a_session_that_is_not_as_expected_names_nothing() {
    let with = |key: &str, value: Value| {
        let mut file = its_file("front");
        file[key] = value;
        Some(file.to_string())
    };
    let without = |key: &str| {
        let mut file = its_file("front");
        file.as_object_mut().unwrap().remove(key).unwrap();
        Some(file.to_string())
    };
    let files = [
        None,
        Some(String::new()),
        Some(its_file("front").to_string().replace('}', "")),
        Some(json!([its_file("front")]).to_string()),
        with("nameSource", "auto".into()),
        with("nameSource", "derived".into()),
        with("nameSource", "another".into()),
        with("nameSource", Value::Null),
        with("name", json!(["front"])),
        with("pid", 1.into()),
        with("sessionId", "2".into()),
        with("status", "x".repeat(70_000).into()),
        without("nameSource"),
        without("name"),
        without("pid"),
        without("sessionId"),
    ];
    let sessions = files.map(|file| {
        let place = Place::new();
        if let Some(file) = &file {
            writes(&place, file);
        }
        let mut web = Server::ready(&place, "/src/web");
        assert_eq!(web.name(), "web");
        let waits = waits_in(&place, "1");
        (file, place, web, waits)
    });
    // Each has looked at its file by then.
    std::thread::sleep(Duration::from_millis(3000));
    let sessions = sessions.map(|(file, place, mut web, waits)| {
        assert_eq!(web.name(), "web", "{file:?}");
        writes(&place, &its_file("back").to_string());
        (file, place, web, waits)
    });
    // They go on, and look again.
    for (file, _place, mut web, mut waits) in sessions {
        poll_until(&format!("the name after {file:?}"), || web.name() == "back");
        waits.kill().unwrap();
        waits.wait().unwrap();
    }
}

/// Such a node may run on after an update. It refuses the title, and the hook wakes the session as before.
#[test]
fn a_hook_waits_also_when_an_older_node_does_not_take_the_title() {
    use std::io::{BufRead as _, BufReader};
    let place = Place::new();
    place.folders.prepare().unwrap();
    let listener = UnixListener::bind(place.folders.socket()).unwrap();
    // A hook that asks no more is to fail this at once, not when somebody ends the test.
    listener.set_nonblocking(true).unwrap();
    let waits = titled(&place, "wait", "front");
    let mut waiting = None;
    let mut refused = 0;
    // The hook may ask in any order. After the second refusal there is mail.
    while refused < 2 || waiting.is_none() {
        let (mut client, _) = poll_for("the hook asks", || listener.accept().ok());
        // On a Mac it is like the listener.
        client.set_nonblocking(false).unwrap();
        client.set_read_timeout(Some(DEADLINE)).unwrap();
        let mut request = String::new();
        let mut lines = BufReader::new(client.try_clone().unwrap());
        lines.read_line(&mut request).unwrap();
        if request.starts_with("{\"wait\"") {
            waiting = Some((client, lines));
        } else {
            assert!(request.starts_with("{\"called\""), "{request}");
            let unknown = "not a request that this version of bark knows (column 9)";
            writeln!(client, "{}", json!({"failed": unknown})).unwrap();
            refused += 1;
        }
    }
    let (mut client, mut lines) = waiting.unwrap();
    let mail = json!({"unread": {"from": [["api", 1]], "notices": 0}});
    writeln!(client, "{mail}").unwrap();
    let mut heard = String::new();
    lines.read_line(&mut heard).unwrap();
    assert_eq!(heard, "\"heard\"\n");
    writeln!(client, "\"noted\"").unwrap();
    assert_eq!(end(waits).0, Some(2));
}

/// Choosing the name that it has keeps it too.
#[test]
fn a_chosen_name_does_not_follow_the_title() {
    let place = Place::new();
    let mut web = Server::ready(&place, "/src/web");
    // Before it has a mailbox there may be no node yet, and then the hook does not read its input.
    assert_eq!(web.name(), "web");
    assert!(prompt(&place, "front").contains("you are front now"));
    web.works("rename", json!({"name": "front"}));
    assert_eq!(prompt(&place, "other"), "");
    assert_eq!(web.name(), "front");
}

/// The hook must not wait for an input that never ends.
#[test]
fn an_input_that_stays_open_does_not_hide_what_is_unread() {
    let place = Place::new();
    let mut web = Server::ready(&place, "/src/web");
    web.name();
    Other::new(&place).send("SECRET");
    let mut child = hook(&place, "unread")
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    let open = child.stdin.take();
    let (code, out, _) = said(child.wait_with_output().unwrap());
    drop(open);
    assert_eq!(code, Some(0));
    assert!(out.starts_with("bark: 1 unread"), "{out}");
}
