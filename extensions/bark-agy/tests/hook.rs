//! `bark-agy hook`, as Antigravity runs it before a model call. Here this test stands for the window: it starts
//! the MCP server and the hook, against a node in folders of its own.

mod window;

use std::fs;
use std::io::{BufRead as _, BufReader, Read as _, Write as _};
use std::os::unix::net::UnixListener;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use bark_client::{NOT_KNOWN, Reply, Request, Unread, line};
use bark_testkit::process::{LIMIT, ended_within, output, run, write_program};
use bark_testkit::wait::{poll_until, poll_until_for};
use serde_json::json;
use window::{NOTHING, PROGRAM, Place, ROOT, Server, answered, given, input, tells, turn};

/// How long the hook may take when nothing answers it. It runs before a model call, and the user waits.
const PATIENCE: Duration = Duration::from_secs(4);

fn unread(number: usize) -> String {
    tells(&format!(
        "bark: {number} unread. The tool `inbox` lists them."
    ))
}

#[test]
fn the_processes_between_are_as_many_as_the_tests_say() {
    let place = Place::new();
    let probe = place.path("probe");
    let script = "#!/bin/sh\none=$PPID\ntwo=$(ps -o ppid= -p $one)\nthree=$(ps -o ppid= -p $two)\n\
        echo $one $two $three\n";
    write_program(&probe, script);
    let own = std::process::id().to_string();
    for shell in ["sh", "bash"] {
        for between in 0..3 {
            let ran = given(place.below(between, shell, &probe), "");
            let said = String::from_utf8(ran.stdout).unwrap();
            let above: Vec<_> = said.split_whitespace().collect();
            assert_eq!(above.len(), 3, "{said:?}");
            assert_eq!(above[between], own, "{shell} {between}: {said:?}");
        }
    }
}

#[test]
fn at_the_start_of_a_turn_it_says_how_much_mail_is_unread() {
    let place = Place::with_node();
    let mut web = place.window();
    let mut api = place.other();
    assert_eq!(place.says(&turn()), NOTHING);
    api.send("web", "SECRET one");
    api.send("web", "SECRET two");
    assert_eq!(place.says(&turn()), unread(2));
    // Asking changes nothing.
    assert_eq!(place.says(&turn()), unread(2));
    // Nothing of a message, and not who wrote it: only bark's own words reach the model.
    assert!(!place.says(&turn()).contains("api"));
    assert_eq!(web.inbox()["messages"].as_array().unwrap().len(), 2);
    assert_eq!(api.name(), "api");
}

#[test]
fn it_finds_its_window_whatever_shell_antigravity_starts_it_through() {
    let place = Place::with_node();
    let _web = place.window();
    place.other().send("web", "hello");
    for shell in ["sh", "bash"] {
        let hook = place.below(0, shell, Path::new(PROGRAM));
        assert_eq!(answered(&given(hook, &turn())), unread(1), "{shell}");
    }
    // And through none.
    let hook = place.alone();
    assert_eq!(answered(&given(hook, &turn())), unread(1));
}

#[test]
fn it_does_not_take_a_mailbox_from_further_up() {
    let place = Place::with_node();
    let _web = place.window();
    place.other().send("web", "hello");
    assert_eq!(place.says(&turn()), unread(1));
    // Somebody started an Antigravity from the shell of this window. That one has no mailbox yet, and its
    // hooks must not tell its model about the mail of this window.
    for shell in ["sh", "bash"] {
        for between in 1..3 {
            let hook = place.below(between, shell, Path::new(PROGRAM));
            let said = answered(&given(hook, &turn()));
            assert_eq!(said, NOTHING, "{shell} {between}");
        }
    }
}

#[test]
fn it_says_nothing_when_no_window_above_it_has_a_mailbox() {
    let place = Place::with_node();
    let mut api = place.other();
    assert_eq!(api.name(), "api");
    for between in 0..3 {
        let said = answered(&given(place.hook(between), &turn()));
        assert_eq!(said, NOTHING, "{between}");
    }
}

#[test]
fn it_also_says_what_was_listed_and_not_acknowledged() {
    let place = Place::with_node();
    let mut web = place.window();
    let mut api = place.other();
    api.send("web", "one");
    api.send("web", "two");
    let listed = web.inbox();
    let expected = "bark: 2 listed before, not acknowledged. If you do not know them, the tool `inbox` \
        lists them again.";
    assert_eq!(place.says(&turn()), tells(expected));
    api.send("web", "three");
    let expected =
        "bark: 1 unread, 2 listed before, not acknowledged. The tool `inbox` lists them.";
    assert_eq!(place.says(&turn()), tells(expected));
    let last = web.inbox()["messages"][2]["id"].clone();
    let ids = json!([
        listed["messages"][0]["id"],
        listed["messages"][1]["id"],
        last
    ]);
    web.call("ack", &json!({"ids": ids}));
    assert_eq!(place.says(&turn()), NOTHING);
}

/// They may have been read, so it must not say that they were not delivered.
#[test]
fn it_also_says_what_ended_without_an_acknowledgement() {
    let mut place = Place::new();
    fs::write(
        place.folders.config.join("config.toml"),
        "message_ttl = \"1s\"\n",
    )
    .unwrap();
    place.start();
    let mut web = place.window();
    let mut api = place.other();
    web.send("api", "hello");
    // The first makes the node look at the mailbox, and the second tell the sender.
    let mut looks = || {
        api.inbox();
        let id = "00000000-0000-4000-8000-000000000000";
        api.ask(
            "tools/call",
            &json!({"name": "ack", "arguments": {"ids": [id]}}),
        );
    };
    // This test is the window, so the node would not tell it what the hook is told. Its log says when.
    let log = Request::Log {
        id: None,
        at_most: 10,
    };
    poll_until_for("the message has expired", LIMIT, || {
        looks();
        let log = place.ask(&log).map(|log| line(&log));
        log.is_some_and(|log| String::from_utf8_lossy(&log).contains("\"expired\""))
    });
    looks();
    let expected =
        "bark: 1 of yours ended without an acknowledgement. The tool `inbox` lists them.";
    assert_eq!(place.says(&turn()), tells(expected));
}

#[test]
fn it_says_it_only_before_the_first_model_call_of_a_turn_that_the_user_started() {
    let place = Place::new();
    let _node = mail(&place);
    assert_eq!(place.says(&input(0, ROOT).to_string()), unread(1));
    // After each tool call of the turn it runs again.
    for number in [1, 2, 11] {
        assert_eq!(place.says(&input(number, ROOT).to_string()), NOTHING);
    }
    // In a conversation that an agent started for a part of its work.
    let part = "7d1a2f66-3f0e-4c57-9b1c-0c1d2e3f4a5b";
    assert_eq!(place.says(&input(0, part).to_string()), NOTHING);
    // On another event, the answer would have another shape.
    for event in ["SessionStart", "Stop", "PreToolUse", ""] {
        let mut other = input(0, ROOT);
        other["hookEventName"] = event.into();
        assert_eq!(place.says(&other.to_string()), NOTHING, "{event}");
    }
}

#[test]
fn it_takes_an_input_without_the_fields_that_antigravity_may_leave_out() {
    let place = Place::new();
    let _node = mail(&place);
    // A number that is 0 is often not written, and one field is in no documentation.
    for missing in ["invocationNum", "rootConversationId", "hookEventName"] {
        let mut input = input(0, ROOT);
        input.as_object_mut().unwrap().shift_remove(missing);
        assert_eq!(place.says(&input.to_string()), unread(1), "{missing}");
    }
    // And one with more than it knows.
    let mut more = input(0, ROOT);
    more["somethingNew"] = json!({"a": [1, 2]});
    assert_eq!(place.says(&more.to_string()), unread(1));
}

#[test]
fn whatever_it_is_given_it_answers_what_antigravity_can_read() {
    let place = Place::new();
    let _node = mail(&place);
    let inputs = [
        "",
        "\n",
        "not JSON",
        "{",
        "[]",
        "5",
        "null",
        "{\"invocationNum\": \"0\"}",
        "{\"invocationNum\": -1}",
        "{\"invocationNum\": 0, \"conversationId\": 5}",
        "{\"hookEventName\": 5}",
        "\u{1b}[31m",
    ];
    for input in inputs {
        assert_eq!(place.says(input), NOTHING, "{input:?}");
    }
    let long = format!("{{\"lastUserInput\": \"{}\"}}", "a".repeat(1 << 20));
    assert_eq!(place.says(&long), unread(1));
}

#[test]
fn whatever_else_is_on_its_line_it_answers_what_antigravity_can_read() {
    let place = Place::new();
    let _node = mail(&place);
    for more in [&["--anything"][..], &["more"], &["--bark"], &["hook"]] {
        let mut hook = place.alone();
        hook.args(more);
        assert_eq!(answered(&given(hook, &turn())), NOTHING, "{more:?}");
    }
}

#[test]
fn it_answers_also_when_it_can_open_nothing() {
    let place = Place::new();
    let _node = mail(&place);
    let mut hook = place.program(Path::new("sh"));
    // Its input, its two outputs, and one more. That one is needed to load it, so nothing that this test got from
    // whoever started it may lie there.
    hook.args(["-c", "exec 3<&-; ulimit -n 4; exec \"$0\" hook", PROGRAM]);
    hook.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    assert_eq!(answered(&given(hook, &turn())), NOTHING);
}

#[test]
fn a_call_that_is_not_the_first_of_a_turn_does_not_reach_for_the_node() {
    let place = Place::new();
    place.folders.prepare().unwrap();
    let node = UnixListener::bind(place.folders.socket()).unwrap();
    assert_eq!(place.says(&input(1, ROOT).to_string()), NOTHING);
    assert_eq!(place.says("not JSON"), NOTHING);
    node.set_nonblocking(true).unwrap();
    let came = node.accept().map(|_| ());
    assert_eq!(
        came.map_err(|error| error.kind()),
        Err(std::io::ErrorKind::WouldBlock)
    );
}

#[test]
fn it_does_not_wait_for_an_input_that_never_ends() {
    let place = Place::new();
    let _node = mail(&place);
    let mut hook = place.hook(0).spawn().unwrap();
    // Not closed while it runs.
    let stdin = hook.stdin.take().unwrap();
    assert!(ended_within(&mut hook, PATIENCE).success());
    drop(stdin);
    assert_eq!(answered(&output(hook)), NOTHING);
}

#[test]
fn without_a_node_it_says_nothing_and_starts_none() {
    let place = Place::new();
    for between in 0..2 {
        let said = answered(&given(place.hook(between), &turn()));
        assert_eq!(said, NOTHING);
    }
    assert!(!place.folders.runtime.exists());
    assert!(!place.folders.data.exists());
}

#[test]
fn a_node_that_does_not_answer_costs_the_user_a_moment_and_no_more() {
    let place = Place::with_node();
    let _web = place.window();
    place.other().send("web", "hello");
    assert_eq!(place.says(&turn()), unread(1));
    let node = place.node.as_ref().unwrap().id().to_string();
    let signal = |name: &str| {
        let sent = run(Command::new("kill").args([name, &node]));
        assert!(sent.status.success(), "{sent:?}");
    };
    signal("-STOP");
    let started = Instant::now();
    let said = answered(&given(place.hook(0), &turn()));
    let took = started.elapsed();
    signal("-CONT");
    assert_eq!(said, NOTHING);
    assert!(took < PATIENCE, "{took:?}");
    poll_until("the node answers again", || {
        place.says(&turn()) == unread(1)
    });
}

/// Something that stands for a node. It answers a hook that names its conversation with the first line, and each other
/// request on a connection with the next of these.
/// It serves one hook after the other, and gives back what each asked.
fn stand_in(place: &Place, named: Vec<u8>, replies: Vec<Vec<u8>>) -> Receiver<Vec<String>> {
    place.folders.prepare().unwrap();
    let listener = UnixListener::bind(place.folders.socket()).unwrap();
    let (sender, asked) = channel();
    std::thread::spawn(move || {
        for stream in listener.incoming().map_while(Result::ok) {
            let mut requests = Vec::new();
            let mut lines = BufReader::new(&stream).lines();
            let mut replies = replies.iter();
            while let Some(Ok(request)) = lines.next() {
                let names = request.contains("in_conversation");
                requests.push(request);
                let reply = match names {
                    true => Some(&named),
                    false => replies.next(),
                };
                match reply {
                    Some(reply) => (&stream).write_all(reply).unwrap(),
                    // It says no more, and keeps the connection.
                    None => {
                        let _ = (&stream).read(&mut [0; 1]);
                    }
                }
            }
            if sender.send(requests).is_err() {
                break;
            }
        }
    });
    asked
}

fn text(request: &Request) -> String {
    String::from_utf8(line(request)).unwrap().trim().into()
}

/// What the hook says and asks when this test is its window.
fn asked_by_the_hook() -> [String; 2] {
    let session = i32::try_from(std::process::id()).unwrap();
    let conversation = ROOT.into();
    let is_in = Request::InConversation {
        session,
        conversation,
    };
    [
        text(&is_in),
        text(&Request::Unread {
            session,
            conversation: None,
        }),
    ]
}

/// The answer to the first of them.
fn noted() -> Vec<u8> {
    line(&Reply::Noted)
}

/// A stand-in for a node in which this test is a window with one unread message. For the tests that are about
/// what the hook is given, and not about the node.
fn mail(place: &Place) -> Receiver<Vec<String>> {
    let reply = Reply::Unread(Unread {
        from: vec![("api".into(), 1)],
        ..Unread::default()
    });
    stand_in(place, noted(), vec![line(&reply)])
}

#[test]
fn it_asks_for_the_mailbox_of_the_window_and_for_no_other() {
    let place = Place::new();
    let reply = Reply::Unread(Unread {
        from: vec![("api".into(), 2), ("web@laptop".into(), 1)],
        ..Unread::default()
    });
    let asked = stand_in(&place, noted(), vec![line(&reply)]);
    assert_eq!(place.says(&turn()), unread(3));
    // About the process right above it, and no other: the node knows whether that one has a mailbox.
    let asked = asked.recv_timeout(LIMIT).unwrap();
    assert_eq!(asked, asked_by_the_hook());
}

/// The window has gone back to an older conversation, and its agent has called no tool of bark there yet.
#[test]
fn the_window_gets_the_mailbox_of_its_conversation_with_the_prompt() {
    let older = "0b1f8a52-4c8e-4f0e-9d57-2f6f0c1f7a11";
    let place = Place::with_node();
    let mut before = Server::start(place.mcp());
    assert!(before.call_in(older, "who").starts_with("You are web.\n"));
    let mut web = Server::start(place.mcp());
    let who = web.call_in(ROOT, "who");
    assert!(who.starts_with("You are web-2.\n"), "{who}");
    drop(before);
    let mut api = place.other();
    api.send("web", "for the older one");
    assert_eq!(place.says(&turn()), NOTHING);
    let mut goes_back = input(0, older);
    goes_back["rootConversationId"] = json!(older);
    let named =
        "bark: you are web now. The conversation that you go on with had this mailbox before.";
    let mail = "bark: 1 unread. The tool `inbox` lists them.";
    let expected = tells(&format!("{named}\n{mail}"));
    assert_eq!(place.says(&goes_back.to_string()), expected);
    // This is not in that mailbox.
    api.send("web-2", "for the other one");
    assert_eq!(place.says(&goes_back.to_string()), tells(mail));
    let listed = web.call_in(older, "inbox");
    assert!(listed.contains("for the older one"), "{listed}");
    assert!(!listed.contains("for the other one"), "{listed}");
}

/// The hook had put it into the mailbox of another one. It did not get through at the next prompt, or is turned off by then.
#[test]
fn a_call_is_for_the_mailbox_of_its_conversation_whatever_the_hook_said_before() {
    let older = "0b1f8a52-4c8e-4f0e-9d57-2f6f0c1f7a11";
    let place = Place::with_node();
    let mut before = Server::start(place.mcp());
    assert!(before.call_in(older, "who").starts_with("You are web.\n"));
    let mut web = Server::start(place.mcp());
    assert!(web.call_in(ROOT, "who").starts_with("You are web-2.\n"));
    drop(before);
    let mut api = place.other();
    api.send("web", "for the older one");
    let mut goes_back = input(0, older);
    goes_back["rootConversationId"] = json!(older);
    let said = place.says(&goes_back.to_string());
    assert!(said.contains("you are web now"), "{said}");
    let listed = web.call_in(ROOT, "inbox");
    assert!(!listed.contains("for the older one"), "{listed}");
    let who = web.call_in(ROOT, "who");
    assert!(who.starts_with("You are web-2.\n"), "{who}");
    let listed = web.call_in(older, "inbox");
    assert!(listed.contains("for the older one"), "{listed}");
}

/// Its input may leave the conversation out. Then it is not named, and the mail is.
#[test]
fn without_a_conversation_it_asks_for_the_mail_alone() {
    let place = Place::new();
    let reply = Reply::Unread(Unread {
        from: vec![("api".into(), 1)],
        ..Unread::default()
    });
    let asked = stand_in(&place, noted(), vec![line(&reply)]);
    assert_eq!(place.says("{}"), unread(1));
    let asked = asked.recv_timeout(LIMIT).unwrap();
    assert_eq!(asked, asked_by_the_hook()[1..]);
}

#[test]
fn it_says_each_kind_from_the_first_one_on() {
    let place = Place::new();
    let reply = Reply::Unread(Unread {
        notices: 1,
        listed: 1,
        ..Unread::default()
    });
    let _node = stand_in(&place, noted(), vec![line(&reply)]);
    let expected = "bark: 1 of yours ended without an acknowledgement, 1 listed before, not acknowledged. The \
        tool `inbox` lists them.";
    assert_eq!(place.says(&turn()), tells(expected));
}

/// The node says it once, so nobody else would tell the agent.
#[test]
fn it_says_the_new_name_of_the_session() {
    let named =
        "bark: you are web-2 now. The conversation that you go on with had this mailbox before.";
    for (number, expected) in [
        (0, named.to_owned()),
        (
            1,
            format!("{named}\nbark: 1 unread. The tool `inbox` lists them."),
        ),
    ] {
        let place = Place::new();
        let from = (number > 0).then(|| ("api".into(), number));
        let reply = Reply::Unread(Unread {
            from: from.into_iter().collect(),
            went_to: Some("web-2".parse().unwrap()),
            ..Unread::default()
        });
        let _node = stand_in(&place, noted(), vec![line(&reply)]);
        assert_eq!(place.says(&turn()), tells(&expected));
    }
}

/// Their sum is more than a number holds, and adding them up stops the program where it checks that.
#[test]
fn a_node_whose_numbers_break_it_gets_the_answer_that_changes_nothing() {
    let place = Place::new();
    let reply = Reply::Unread(Unread {
        from: vec![("api".into(), usize::MAX), ("web@laptop".into(), 1)],
        ..Unread::default()
    });
    let _node = stand_in(&place, noted(), vec![line(&reply)]);
    assert_eq!(place.says(&turn()), NOTHING);
}

#[test]
fn an_older_node_that_does_not_know_the_conversation_is_asked_for_the_mail_all_the_same() {
    let refused = line(&Reply::Failed(format!("{NOT_KNOWN}: unknown variant")));
    let mail = line(&Reply::Unread(Unread {
        from: vec![("api".into(), 1)],
        ..Unread::default()
    }));
    for (second, expected) in [(mail, unread(1)), (refused.clone(), NOTHING.into())] {
        let place = Place::new();
        let asked = stand_in(&place, refused.clone(), vec![second]);
        assert_eq!(place.says(&turn()), expected);
        assert_eq!(asked.recv_timeout(LIMIT).unwrap(), asked_by_the_hook());
    }
}

#[test]
fn an_answer_that_it_cannot_read_is_no_news() {
    for reply in [
        b"not JSON\n".to_vec(),
        b"{\"unread\": 5}\n".to_vec(),
        line(&Reply::Failed("no".into())),
        line(&Reply::Noted),
        line(&Reply::Processes(Vec::new())),
    ] {
        let place = Place::new();
        let _asked = stand_in(&place, noted(), vec![reply.clone()]);
        assert_eq!(place.says(&turn()), NOTHING, "{reply:?}");
    }
}

#[test]
fn a_node_that_never_answers_costs_the_user_a_moment_and_no_more() {
    let place = Place::new();
    let _asked = stand_in(&place, noted(), Vec::new());
    let mut hook = place.hook(0).spawn().unwrap();
    hook.stdin
        .take()
        .unwrap()
        .write_all(turn().as_bytes())
        .unwrap();
    assert!(ended_within(&mut hook, PATIENCE).success());
    assert_eq!(answered(&output(hook)), NOTHING);
}
