//! A session whose agent program has no hook that waits for mail. Its `bark mcp` waits at the node, on a second
//! connection, and has the extension of the agent program wake the session. Here a stand-in is the extension.

mod place;
mod server;
mod standin;

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::os::unix::process::ExitStatusExt as _;
use std::process::Command;
use std::time::{Duration, Instant};

use bark_testkit::process::{LIMIT, ended_within, run, write_program};
use bark_testkit::wait::{poll_until, poll_until_for};
use place::{BARK, Place, beside, extension};
use rustix::process::{Pid, Signal, kill_process};
use serde_json::{Value, json};
use server::{Server, listens, nothing_wakes, only_runs, sees};
use standin::{StandIn, THREAD, calls};

/// What Codex calls itself in the handshake.
const CODEX: &str = "codex-mcp-client";

/// Longer than the pause of the node between two times that it wakes one session: what has not come by
/// then does not come.
const NEVER: Duration = Duration::from_secs(4);
/// The same for a session that nothing has woken before: there is no pause then.
const NEVER_YET: Duration = Duration::from_secs(1);

/// At most so often bark asks an extension again that did not say yes or no.
const NOT_YET: Duration = Duration::from_secs(60);
/// Until then. A test that waits for this takes a minute by itself. On a very busy computer the stand-in may miss its
/// time too, and then it is a minute more until bark asks the next time.
const ASKED_AGAIN: Duration = Duration::from_secs(150);

/// How long a server may take to end: Claude Code waits for that when somebody closes its window. It is a
/// matter of milliseconds, and the rest is for a busy computer.
const AT_ONCE: Duration = Duration::from_secs(2);

/// A session of Codex next to the stand-in, which has called a tool: before that it has no mailbox, and
/// has not said which conversation it is. Its mailbox is `here`.
fn woken_by(place: &Place, extension: &StandIn) -> Server {
    let mut here = extension.session(place, CODEX);
    let said = calls(&mut here, "who", &json!({}), Some(THREAD));
    assert!(said.starts_with("You are here."), "{said}");
    here
}

/// Waits until mail wakes `here`, which has just called its first tool. On a very busy computer its extension may
/// not have answered in time: then bark asks again a minute later.
fn waits(here: &mut Server, api: &mut Server, thread: Option<&str>) {
    let wakes = "Your message wakes: here.";
    poll_until_for("the session to wait for mail", ASKED_AGAIN, || {
        let waits = sees(api, wakes);
        if !waits {
            calls(here, "who", &json!({}), thread);
        }
        waits
    });
}

/// Another session, of Claude Code, which writes to it and sees how it is.
fn other(place: &Place) -> Server {
    let mut api = Server::ready(place, "/src/api");
    assert_eq!(api.name(), "api");
    api
}

fn sends(api: &mut Server, to: &str, text: &str) {
    api.works("send", json!({"to": to, "text": text}));
}

/// Waits until the extension was started so often, and gives how.
fn asked(extension: &StandIn, times: usize) -> Vec<String> {
    poll_until("the extension to be asked", || {
        extension.asked().len() >= times
    });
    extension.asked()
}

#[test]
fn mail_wakes_a_session_through_its_extension_and_again_only_after_it_has_listed() {
    let place = Place::new();
    let extension = StandIn::new("codex");
    let mut here = woken_by(&place, &extension);
    let mut api = other(&place);
    waits(&mut here, &mut api, Some(THREAD));
    assert_eq!(
        extension.asked(),
        [extension.got("wake --ask", Some(THREAD))]
    );

    sends(&mut api, "here", "1");
    let wake = extension.got("wake", Some(THREAD));
    assert_eq!(asked(&extension, 2)[1], wake);
    // It was woken, and has not listed yet: it knows that there is mail, and more of it wakes it no more.
    only_runs(&mut api, "here");
    sends(&mut api, "here", "2");
    std::thread::sleep(NEVER);
    assert_eq!(extension.asked().len(), 2);

    let listed = calls(&mut here, "inbox", &json!({}), Some(THREAD));
    assert!(listed.contains("\"text\":\"2\""), "{listed}");
    listens(&mut api, "here");
    std::thread::sleep(NEVER);
    assert_eq!(extension.asked().len(), 2, "what it has listed");
    sends(&mut api, "here", "3");
    assert_eq!(asked(&extension, 3)[2], wake);
    // Whether it wakes at all was asked once, and which program it is before that.
    assert_eq!(extension.asked().len(), 3);
    assert_eq!(extension.versions(), 1);
}

/// It is asked once, after the first call. Whatever else it says than that it wakes: nothing waits for mail,
/// so others see that a message does not wake this session, and it is never asked to wake.
#[test]
fn an_extension_that_does_not_wake_is_asked_once_and_never_to_wake() {
    type Change = fn(&StandIn);
    let cases: [(&str, Change, usize); 5] = [
        ("it says no", |it| it.ends("ask", 1), 1),
        ("it is turned off", |it| it.ends("ask", 3), 1),
        ("it does not know the question", |it| it.ends("ask", 2), 1),
        (
            "it was made for another bark",
            |it| it.says_it_is("bark-codex 0.2.0\nbark extension 2\n"),
            0,
        ),
        (
            "it is no extension",
            |it| it.says_it_is("bark-codex 0.2.0\n"),
            0,
        ),
    ];
    for (case, change, asks) in cases {
        let place = Place::new();
        let extension = StandIn::new("codex");
        change(&extension);
        let mut here = woken_by(&place, &extension);
        poll_until("the extension to be asked", || extension.versions() == 1);
        assert_eq!(asked(&extension, asks).len(), asks, "{case}");
        let mut api = other(&place);
        calls(&mut here, "who", &json!({}), Some(THREAD));
        sends(&mut api, "here", "1");
        std::thread::sleep(NEVER_YET);
        nothing_wakes(&mut api, "here");
        let wake_asked = extension.got("wake --ask", Some(THREAD));
        assert_eq!(extension.asked(), vec![wake_asked; asks], "{case}");
        assert_eq!(extension.versions(), 1, "{case}");
        assert_eq!(here.inbox()["messages"][0]["text"], "1", "{case}");
    }
}

/// An extension may need something from the session first. It says so with 5, and is asked again after a later
/// call: not before a minute is over, and then also when that call came sooner. From then on all is as if it had
/// said yes the first time, also for the mail that came meanwhile.
#[test]
fn an_extension_that_does_not_wake_yet_is_asked_again_after_a_later_call() {
    let place = Place::new();
    let extension = StandIn::new("codex");
    extension.ends("ask", 5);
    let started = Instant::now();
    let mut here = woken_by(&place, &extension);
    asked(&extension, 1);
    let mut api = other(&place);
    only_runs(&mut api, "here");
    extension.ends("ask", 0);
    for _ in 0..3 {
        calls(&mut here, "who", &json!({}), Some(THREAD));
    }
    sends(&mut api, "here", "1");
    std::thread::sleep(NEVER_YET);
    only_runs(&mut api, "here");
    assert_eq!(extension.asked().len(), 1);
    poll_until_for("the extension to be asked again", ASKED_AGAIN, || {
        extension.asked().len() > 1
    });
    assert!(started.elapsed() >= NOT_YET, "{:?}", started.elapsed());
    let ask = extension.got("wake --ask", Some(THREAD));
    let wake = extension.got("wake", Some(THREAD));
    assert_eq!(asked(&extension, 3), [ask.clone(), ask, wake]);
}

/// Only 5 means that, and only a later call makes bark ask: a session in which nothing happens has nothing new.
#[test]
fn no_other_end_is_asked_again_and_without_a_later_call_none_is() {
    let sessions = [1, 2, 3, 4, 6, 5].map(|code| {
        let place = Place::new();
        let extension = StandIn::new("codex");
        extension.ends("ask", code);
        let here = woken_by(&place, &extension);
        asked(&extension, 1);
        (code, place, extension, here)
    });
    std::thread::sleep(NOT_YET + NEVER_YET);
    for (code, _place, extension, mut here) in sessions {
        assert_eq!(extension.asked().len(), 1, "{code} without a call");
        calls(&mut here, "who", &json!({}), Some(THREAD));
        if code == 5 {
            asked(&extension, 2);
        }
        std::thread::sleep(NEVER_YET);
        let times = if code == 5 { 2 } else { 1 };
        assert_eq!(extension.asked().len(), times, "{code} after a call");
    }
}

/// The real part for Codex, with a Codex that refuses the line, as it does for a subagent. Nobody shall wait for a
/// session that no message wakes.
#[test]
fn a_session_that_codex_refuses_to_wake_is_not_said_to_wake() {
    let place = Place::new();
    let home = tempfile::tempdir().unwrap();
    write_program(
        &home.path().join("codex"),
        "#!/bin/sh\necho \"$1\" >> \"$CODEX_HOME/calls\"\nexit 1\n",
    );
    std::fs::write(home.path().join("bark.toml"), "wake = true\n").unwrap();
    let mut command = Command::new(place::only("with-codex", &["codex"]).join("bark"));
    command.arg("mcp").envs(place.environment());
    command.env("CODEX_HOME", home.path());
    command.env("PATH", format!("{}:/usr/bin:/bin", home.path().display()));
    let folder = home.path().join("here");
    std::fs::create_dir(&folder).unwrap();
    server::as_another(&mut command, &folder);
    let mut here = Server::run(command);
    here.initialize_as(json!({"name": CODEX, "version": "0.180.0"}), "2025-11-25");
    calls(&mut here, "who", &json!({}), Some(THREAD));
    let mut api = other(&place);
    waits(&mut here, &mut api, Some(THREAD));
    sends(&mut api, "here", "1");
    poll_until("codex to be asked", || {
        std::fs::read_to_string(home.path().join("calls")).is_ok_and(|calls| calls == "queue\n")
    });
    // For a moment that is so after any wake.
    std::thread::sleep(NEVER_YET);
    only_runs(&mut api, "here");
    // It still has the message. And a session that was woken would wait for mail again once it has listed, so
    // that a message is said to wake it.
    let listed = calls(&mut here, "inbox", &json!({}), Some(THREAD));
    assert!(listed.contains("\"text\":\"1\""), "{listed}");
    std::thread::sleep(NEVER);
    only_runs(&mut api, "here");
}

/// After it said that it wakes, an update may take its file away for a moment, or leave one that cannot be started.
/// What did not start has told nobody: others see that a message does not wake the session, and a minute later bark
/// has it woken for the mail that came. For that the session need not call anything.
#[test]
fn a_wake_that_did_not_start_has_told_nobody_and_is_made_up_for() {
    let sessions = ["gone", "not to be run"].map(|case| {
        let place = Place::new();
        let extension = StandIn::new("codex");
        let mut here = woken_by(&place, &extension);
        let mut api = other(&place);
        waits(&mut here, &mut api, Some(THREAD));
        let lies = extension.bark().with_file_name("bark-codex");
        let away = lies.with_file_name("away");
        std::fs::rename(&lies, &away).unwrap();
        if case == "not to be run" {
            std::fs::write(&lies, "").unwrap();
        }
        let sent = Instant::now();
        sends(&mut api, "here", "1");
        only_runs(&mut api, "here");
        std::thread::sleep(NEVER_YET);
        only_runs(&mut api, "here");
        std::fs::rename(&away, &lies).unwrap();
        (case, place, extension, here, sent)
    });
    for (case, _place, extension, _here, sent) in sessions {
        poll_until_for("the session to be woken", ASKED_AGAIN, || {
            extension.asked().len() > 1
        });
        assert!(sent.elapsed() >= NOT_YET, "{case}: {:?}", sent.elapsed());
        let ask = extension.got("wake --ask", Some(THREAD));
        let wake = extension.got("wake", Some(THREAD));
        assert_eq!(extension.asked(), [ask, wake], "{case}");
    }
}

/// What the extension was asked, in short.
fn questions(extension: &StandIn) -> Vec<&'static str> {
    let asked = extension.asked();
    let short = asked.iter().map(|it| match it.contains("--ask") {
        true => "ask",
        false => "wake",
    });
    short.collect()
}

/// A session with mail whose extension said that it cannot wake it for now.
fn woken_not_yet(place: &Place, extension: &StandIn) -> (Server, Server, Instant) {
    let mut here = woken_by(place, extension);
    let mut api = other(place);
    waits(&mut here, &mut api, Some(THREAD));
    extension.ends("wake", 5);
    let sent = Instant::now();
    sends(&mut api, "here", "1");
    poll_until("the extension to end", || extension.woke() == ["5"]);
    only_runs(&mut api, "here");
    (here, api, sent)
}

/// Three times a wake, with a minute before each but the first, then a minute and the question whether it wakes. The rest
/// is for a busy computer.
const GIVEN_UP: Duration = Duration::from_secs(270);

/// It may have told the session or not. An idle one calls nothing, and its agent program may only have been slow just
/// then. So bark has it woken again, and then all is as if that had been the first time.
#[test]
fn a_wake_that_cannot_for_now_is_repeated_by_itself() {
    let place = Place::new();
    let extension = StandIn::new("codex");
    let (mut here, mut api, sent) = woken_not_yet(&place, &extension);
    extension.ends("wake", 0);
    poll_until_for("the session to be woken again", ASKED_AGAIN, || {
        extension.woke() == ["5", "0"]
    });
    assert!(sent.elapsed() >= NOT_YET, "{:?}", sent.elapsed());
    assert_eq!(questions(&extension), ["ask", "wake", "wake"]);
    // It was woken, and has not listed yet.
    only_runs(&mut api, "here");
    calls(&mut here, "inbox", &json!({}), Some(THREAD));
    listens(&mut api, "here");
}

/// Each of them may have been a turn that its user pays for. So there are three for the same mail, and one more only for a
/// session that calls something after them without listing its inbox: nobody else would tell it. What it calls before
/// changes nothing. That a message wakes the session is said again only when the extension has said so.
///
/// How often and when is tested in `bark-client`, without waiting. This one shows that a session keeps to it.
#[test]
#[ignore = "it takes five minutes"]
fn the_same_mail_wakes_three_times_and_once_more_after_a_later_call() {
    let sessions = ["idle", "lists", "calls", "gets another node"].map(|then| {
        let place = Place::new();
        let extension = StandIn::new("codex");
        let (here, mut api, sent) = woken_not_yet(&place, &extension);
        if then == "gets another node" {
            api.end();
            place.kill();
            api = other(&place);
        }
        (then, place, extension, here, api, sent)
    });
    let threads = sessions.map(|(then, place, extension, mut here, mut api, sent)| {
        std::thread::spawn(move || {
            let mut call = |tool| calls(&mut here, tool, &json!({}), Some(THREAD));
            let mut seen = 1;
            poll_until_for("the third wake", GIVEN_UP, || {
                let wakes = extension.woke().len();
                if wakes > seen {
                    seen = wakes;
                    let least = NOT_YET * (u32::try_from(wakes).unwrap() - 1);
                    assert!(sent.elapsed() >= least, "{then}: {:?}", sent.elapsed());
                }
                if then == "calls" && wakes < 3 {
                    std::thread::sleep(NEVER);
                    call("who");
                }
                wakes == 3
            });
            // A call from before the third one ended is no later one.
            std::thread::sleep(NEVER_YET);
            match then {
                "lists" => drop(call("inbox")),
                "calls" => drop(call("who")),
                _ => {}
            }
            only_runs(&mut api, "here");
            assert_eq!(questions(&extension), ["ask", "wake", "wake", "wake"]);
            let mut expected = vec!["ask", "wake", "wake", "wake", "ask"];
            if then == "calls" {
                // The one more ends with 5 too, and after that it is over.
                expected.extend(["wake", "ask"]);
            }
            poll_until_for("the extension to be asked", ASKED_AGAIN * 2, || {
                questions(&extension).len() >= expected.len()
            });
            listens(&mut api, "here");
            if ["lists", "calls"].contains(&then) {
                call("who");
            }
            std::thread::sleep(NEVER);
            assert_eq!(questions(&extension), expected, "{then}");
            // Mail that comes later wakes as if nothing had been.
            extension.ends("wake", 0);
            sends(&mut api, "here", "2");
            poll_until("the session to be woken", || {
                extension.woke().last().unwrap() == "0"
            });
            expected.push("wake");
            assert_eq!(questions(&extension), expected, "{then}");
            drop(place);
        })
    });
    for thread in threads {
        thread.join().unwrap();
    }
}

/// The next node tells of the old mail and the new together. The old one has had its three wakes, the new one none.
#[test]
#[ignore = "it takes four minutes"]
fn mail_that_comes_with_another_node_during_the_third_wake_has_its_own() {
    let place = Place::new();
    let extension = StandIn::new("codex");
    let (_here, mut api, _) = woken_not_yet(&place, &extension);
    poll_until_for("the second wake", ASKED_AGAIN, || {
        extension.woke().len() == 2
    });
    extension.hangs(true);
    poll_until_for("the third wake", ASKED_AGAIN, || {
        extension.hanging().is_some()
    });
    api.end();
    place.kill();
    api = other(&place);
    sends(&mut api, "here", "2");
    extension.hangs(false);
    extension.ends("wake", 0);
    poll_until_for("the wake for the second message", ONCE_MORE, || {
        extension.woke() == ["5", "5", "0"]
    });
}

/// The same during the first wake, so it takes a minute. The second message is new mail, and the first wake for it says that
/// it cannot. Only after a later one for the same mail would that be a reason to ask whether the extension wakes at all.
#[test]
fn mail_that_comes_with_another_node_during_a_wake_is_new() {
    let place = Place::new();
    let extension = StandIn::new("codex");
    let mut here = woken_by(&place, &extension);
    let mut api = other(&place);
    waits(&mut here, &mut api, Some(THREAD));
    let before = questions(&extension).len();
    extension.ends("wake", 5);
    extension.holds();
    sends(&mut api, "here", "1");
    poll_until("the first wake", || extension.is_held());
    extension.ends("wake", 1);
    extension.ends("ask", 1);
    // Until that wake has ended, nobody asks the next node for mail. So it tells of both at once.
    api.end();
    place.kill();
    api = other(&place);
    sends(&mut api, "here", "2");
    extension.lets_go();
    poll_until_for("the wake for the second message", ASKED_AGAIN, || {
        extension.woke().last().is_some_and(|code| code == "1")
    });
    listens(&mut api, "here");
    assert_eq!(questions(&extension)[before..], ["wake", "wake"]);
}

/// The extension said that it cannot. So nobody is promised that a message wakes the session before it has said anew that
/// it would.
#[test]
fn after_a_wake_that_cannot_for_now_and_one_that_cannot_the_extension_is_asked_first() {
    let place = Place::new();
    let extension = StandIn::new("codex");
    let (_here, mut api, _) = woken_not_yet(&place, &extension);
    extension.ends("ask", 5);
    extension.ends("wake", 1);
    poll_until_for("the second wake", ASKED_AGAIN, || {
        extension.woke() == ["5", "1"]
    });
    poll_until("the extension to be asked", || {
        questions(&extension) == ["ask", "wake", "wake", "ask"]
    });
    std::thread::sleep(NEVER);
    only_runs(&mut api, "here");
}

/// The next node tells of the old mail and the new together, but what is to wake nobody brings no wakes of its own.
#[test]
#[ignore = "it takes four minutes"]
fn quiet_mail_that_comes_with_another_node_brings_no_more_wakes() {
    let place = Place::new();
    let extension = StandIn::new("codex");
    let (_here, mut api, _) = woken_not_yet(&place, &extension);
    poll_until_for("the second wake", ASKED_AGAIN, || {
        extension.woke().len() == 2
    });
    extension.hangs(true);
    poll_until_for("the third wake", ASKED_AGAIN, || {
        extension.hanging().is_some()
    });
    api.end();
    place.kill();
    api = other(&place);
    let quiet = json!({"to": "here", "text": "thank you", "no_hurry": true});
    api.works("send", quiet);
    extension.hangs(false);
    std::thread::sleep(ONCE_MORE);
    assert_eq!(extension.woke(), ["5", "5"], "{:?}", questions(&extension));
}

/// As while it is updated. One "no" right after a wake that did not work for now is not the last word: otherwise nothing
/// would wake this session any more, for as long as it runs.
#[test]
fn an_agent_program_that_was_away_for_a_moment_is_tried_again() {
    let place = Place::new();
    let extension = StandIn::new("codex");
    let (_here, mut api, _) = woken_not_yet(&place, &extension);
    extension.ends("wake", 1);
    extension.ends("ask", 1);
    poll_until_for("the second wake", ASKED_AGAIN, || {
        extension.woke() == ["5", "1"]
    });
    poll_until("the extension to be asked", || {
        questions(&extension) == ["ask", "wake", "wake", "ask"]
    });
    std::thread::sleep(NEVER);
    only_runs(&mut api, "here");
    extension.ends("wake", 0);
    extension.ends("ask", 0);
    sends(&mut api, "here", "2");
    poll_until_for("the session to be woken", ASKED_AGAIN, || {
        extension.woke() == ["5", "1", "0"]
    });
}

/// The second one is: nobody is asked for ever.
#[test]
#[ignore = "it takes three minutes"]
fn a_second_no_after_a_wake_that_cannot_for_now_is_the_last_word() {
    let place = Place::new();
    let extension = StandIn::new("codex");
    let (_here, mut api, _) = woken_not_yet(&place, &extension);
    extension.ends("wake", 1);
    extension.ends("ask", 1);
    let all = ["ask", "wake", "wake", "ask", "ask"];
    poll_until_for("the second no", ASKED_AGAIN * 2, || {
        questions(&extension) == all
    });
    nothing_wakes(&mut api, "here");
    sends(&mut api, "here", "2");
    std::thread::sleep(NOT_YET + NEVER);
    assert_eq!(questions(&extension), all);
}

/// Nothing but its server keeps such a session in its mailbox, also in the minute between two wakes. The node that comes
/// knows that nobody has heard of that mail, and the server knows how often it has woken the session for it, and when.
#[test]
fn a_wake_that_cannot_for_now_is_repeated_also_when_the_node_started_again() {
    let threads = [Signal::TERM, Signal::KILL].map(|signal| {
        std::thread::spawn(move || {
            let place = Place::new();
            let extension = StandIn::new("codex");
            let (_here, api, sent) = woken_not_yet(&place, &extension);
            api.end();
            kill_process(place.the_node(), signal).unwrap();
            let mut api = other(&place);
            only_runs(&mut api, "here");
            assert!(sent.elapsed() < NOT_YET, "{signal:?}: {:?}", sent.elapsed());
            poll_until_for("the session to be woken again", ASKED_AGAIN, || {
                extension.woke().len() > 1
            });
            assert!(
                sent.elapsed() >= NOT_YET,
                "{signal:?}: {:?}",
                sent.elapsed()
            );
            assert_eq!(questions(&extension), ["ask", "wake", "wake"], "{signal:?}");
            only_runs(&mut api, "here");
        })
    });
    for thread in threads {
        thread.join().unwrap();
    }
}

/// The same while bark waits until it asks again whether it wakes.
#[test]
fn a_session_that_nothing_wakes_yet_is_there_again_after_the_node_started_again() {
    let place = Place::new();
    let extension = StandIn::new("codex");
    extension.ends("ask", 5);
    let _here = woken_by(&place, &extension);
    asked(&extension, 1);
    let mut api = other(&place);
    only_runs(&mut api, "here");
    api.end();
    place.kill();
    let mut api = other(&place);
    only_runs(&mut api, "here");
    assert_eq!(questions(&extension), ["ask"]);
}

/// No answer in time is no "no", nor a "not yet": the computer may have been busy just then, and that passes without
/// anything that the session does. An idle one calls no tool, and its mail waits.
#[test]
fn an_extension_that_did_not_answer_in_time_is_asked_again_without_a_later_call() {
    let sessions = ["version", "ask"].map(|question| {
        let place = Place::new();
        let extension = StandIn::new("codex");
        extension.is_slow_once(question);
        let began = Instant::now();
        let here = woken_by(&place, &extension);
        let mut api = other(&place);
        poll_until("bark to ask", || !extension.will_be_slow(question));
        only_runs(&mut api, "here");
        sends(&mut api, "here", "1");
        (question, place, extension, here, began)
    });
    for (question, _place, extension, _here, began) in sessions {
        poll_until_for("the session to be woken", ASKED_AGAIN, || {
            extension.asked().len() == 2
        });
        assert!(began.elapsed() >= NOT_YET, "{question}");
        let ask = extension.got("wake --ask", Some(THREAD));
        let wake = extension.got("wake", Some(THREAD));
        assert_eq!(extension.asked(), [ask, wake], "{question}");
    }
}

/// No file next to bark at all: nothing is started, also not one of that name on the `PATH`, and the session works.
#[test]
fn a_session_without_an_extension_is_not_woken_and_works() {
    let place = Place::new();
    let extension = StandIn::new("codex");
    std::fs::remove_file(extension.bark().with_file_name("bark-codex")).unwrap();
    let elsewhere = StandIn::new("codex");
    let mut here = extension.session_with(&place, CODEX, &elsewhere);
    calls(&mut here, "who", &json!({}), Some(THREAD));
    let mut api = other(&place);
    sends(&mut api, "here", "1");
    std::thread::sleep(NEVER_YET);
    nothing_wakes(&mut api, "here");
    assert_eq!(elsewhere.versions(), 0);
    assert_eq!(here.inbox()["messages"][0]["text"], "1");
}

/// None at all is an answer too: bark does not look for it again and again.
#[test]
fn an_extension_that_comes_later_is_not_asked_by_a_session_that_runs() {
    let place = Place::new();
    let extension = StandIn::new("codex");
    let lies = extension.bark().with_file_name("bark-codex");
    let away = lies.with_file_name("away");
    std::fs::rename(&lies, &away).unwrap();
    let mut here = woken_by(&place, &extension);
    std::thread::sleep(NOT_YET + NEVER_YET);
    std::fs::rename(&away, &lies).unwrap();
    calls(&mut here, "who", &json!({}), Some(THREAD));
    std::thread::sleep(NEVER_YET);
    assert_eq!(extension.versions(), 0);
}

#[test]
fn a_session_that_was_not_woken_waits_again_and_one_whose_waking_is_off_waits_no_more() {
    let place = Place::new();
    let extension = StandIn::new("codex");
    let mut here = woken_by(&place, &extension);
    let mut api = other(&place);
    waits(&mut here, &mut api, Some(THREAD));
    // It could not: the window is closed, say. Only mail that comes later tries again.
    extension.ends("wake", 1);
    sends(&mut api, "here", "1");
    asked(&extension, 2);
    listens(&mut api, "here");
    std::thread::sleep(NEVER);
    assert_eq!(extension.asked().len(), 2, "the same mail again");
    sends(&mut api, "here", "2");
    asked(&extension, 3);
    listens(&mut api, "here");
    // Its user turned it off meanwhile.
    extension.ends("wake", 3);
    sends(&mut api, "here", "3");
    asked(&extension, 4);
    nothing_wakes(&mut api, "here");
    sends(&mut api, "here", "4");
    std::thread::sleep(NEVER);
    assert_eq!(extension.asked().len(), 4);
    let wake = extension.got("wake", Some(THREAD));
    assert_eq!(extension.asked()[1..], vec![wake; 3]);
    let listed = here.inbox();
    assert_eq!(listed["messages"].as_array().unwrap().len(), 4, "{listed}");
}

/// The extension asks its agent program, and that may hang. It has 10 seconds, and then it is ended with
/// what it started.
#[test]
fn a_wake_that_does_not_end_is_ended_with_what_it_started() {
    let place = Place::new();
    let extension = StandIn::new("codex");
    let mut here = woken_by(&place, &extension);
    let mut api = other(&place);
    waits(&mut here, &mut api, Some(THREAD));
    extension.hangs(true);
    // From before it starts: this test may notice late that it did.
    let started = Instant::now();
    sends(&mut api, "here", "1");
    poll_until("the extension to hang", || extension.hanging().is_some());
    poll_until("the extension to be ended", || !extension.still_hangs());
    let took = started.elapsed();
    let limits = Duration::from_secs(10)..Duration::from_secs(25);
    assert!(limits.contains(&took), "{took:?}");
}

/// A session with mail whose extension was asked to wake it and said nothing in time. Until bark knows more, nobody is
/// promised that a message wakes it.
fn silently_woken(place: &Place, extension: &StandIn) -> (Server, Server, Instant) {
    let mut here = woken_by(place, extension);
    let mut api = other(place);
    waits(&mut here, &mut api, Some(THREAD));
    extension.hangs(true);
    let sent = Instant::now();
    sends(&mut api, "here", "1");
    poll_until("the extension to hang", || extension.hanging().is_some());
    poll_until("the extension to be ended", || !extension.still_hangs());
    only_runs(&mut api, "here");
    (here, api, sent)
}

/// The first `wake` has 10 seconds, and then it is a minute.
const ONCE_MORE: Duration = Duration::from_secs(90);

/// It may have told the session or not. If nothing comes from that for a minute, bark has it woken once more: else
/// its mail would wait until more of it comes.
#[test]
fn a_silent_wake_is_repeated_when_the_session_calls_nothing() {
    let place = Place::new();
    let extension = StandIn::new("codex");
    let (_here, mut api, sent) = silently_woken(&place, &extension);
    extension.hangs(false);
    poll_until_for("the session to be woken again", ONCE_MORE, || {
        extension.woke() == ["0"]
    });
    assert!(sent.elapsed() >= NOT_YET);
    assert_eq!(questions(&extension), ["ask", "wake", "wake"]);
    // It was woken, and has not listed yet.
    only_runs(&mut api, "here");
}

/// As one that ends with 5: three times, and then only more mail wakes it.
#[test]
#[ignore = "it takes four minutes"]
fn a_wake_that_is_silent_three_times_is_not_repeated_again() {
    let place = Place::new();
    let extension = StandIn::new("codex");
    let (_here, mut api, _) = silently_woken(&place, &extension);
    poll_until_for("bark to ask whether it wakes", GIVEN_UP, || {
        questions(&extension).len() > 4
    });
    listens(&mut api, "here");
    extension.hangs(false);
    std::thread::sleep(NEVER);
    let mut expected = vec!["ask", "wake", "wake", "wake", "ask"];
    assert_eq!(questions(&extension), expected);
    sends(&mut api, "here", "2");
    poll_until("the session to be woken", || extension.woke() == ["0"]);
    expected.push("wake");
    assert_eq!(questions(&extension), expected);
}

/// It knows of its mail then. Whether the extension wakes, bark still has to hear from it: only then others are promised so.
#[test]
fn a_silent_wake_is_not_repeated_when_the_session_has_listed() {
    let place = Place::new();
    let extension = StandIn::new("codex");
    let (mut here, mut api, sent) = silently_woken(&place, &extension);
    extension.hangs(false);
    calls(&mut here, "inbox", &json!({}), Some(THREAD));
    std::thread::sleep(NEVER);
    only_runs(&mut api, "here");
    poll_until_for("bark to ask whether it wakes", ASKED_AGAIN, || {
        questions(&extension).len() > 2
    });
    assert!(sent.elapsed() >= NOT_YET, "{:?}", sent.elapsed());
    listens(&mut api, "here");
    std::thread::sleep(NEVER);
    assert_eq!(questions(&extension), ["ask", "wake", "ask"]);
}

/// A computer is busy for minutes, not for ever: an extension that always hangs is not started for as long as the session
/// is open. A later call has it asked once more.
#[test]
#[ignore = "it takes twelve minutes"]
fn an_extension_that_never_answers_is_asked_ten_times_by_itself() {
    let place = Place::new();
    let extension = StandIn::new("codex");
    extension.is_slow_once("ask");
    let mut here = woken_by(&place, &extension);
    for time in 1..=10 {
        poll_until_for("bark to ask", ASKED_AGAIN, || {
            !extension.will_be_slow("ask")
        });
        assert_eq!(extension.versions(), time);
        extension.is_slow_once("ask");
    }
    std::thread::sleep(ASKED_AGAIN);
    assert!(extension.will_be_slow("ask"));
    calls(&mut here, "who", &json!({}), Some(THREAD));
    poll_until("bark to ask", || !extension.will_be_slow("ask"));
    assert_eq!(extension.versions(), 11);
}

/// What is started for a session does not outlive its server: not when the agent program closes it, and
/// not when it ends it with a signal.
#[test]
fn a_wake_ends_when_the_server_of_its_session_ends() {
    type End = fn(&mut Server);
    let closes: End = |here| drop(here.input.take());
    let terminates: End = |here| {
        let here = Pid::from_child(&here.child);
        kill_process(here, Signal::TERM).unwrap();
    };
    for (case, end) in [("closed", closes), ("ended with a signal", terminates)] {
        let place = Place::new();
        let extension = StandIn::new("codex");
        let mut here = woken_by(&place, &extension);
        let mut api = other(&place);
        waits(&mut here, &mut api, Some(THREAD));
        extension.hangs(true);
        sends(&mut api, "here", "1");
        poll_until("the extension to hang", || extension.hanging().is_some());
        assert!(extension.still_hangs(), "{case}");
        let ending = Instant::now();
        end(&mut here);
        ended_within(&mut here.child, LIMIT);
        let took = ending.elapsed();
        assert!(took < AT_ONCE, "{case}: {took:?}");
        poll_until("the extension to be ended", || !extension.still_hangs());
    }
}

const ENDS: [(Signal, i32); 3] = [(Signal::TERM, 143), (Signal::INT, 130), (Signal::HUP, 129)];

/// A signal ends the server at once, as if it did not ask for signals: also while a call waits for a node that
/// hangs, and whether or not the agent program still holds its input open. How it ended says which one it was.
#[test]
fn a_signal_ends_the_server_at_once_also_while_the_node_hangs() {
    for (signal, code) in ENDS {
        let place = Place::new();
        let extension = StandIn::new("codex");
        let mut here = woken_by(&place, &extension);
        let mut api = other(&place);
        waits(&mut here, &mut api, Some(THREAD));
        let node = place.the_node();
        kill_process(node, Signal::STOP).unwrap();
        standin::begins(&mut here, "inbox", &json!({}));
        // Until the call waits for the node.
        std::thread::sleep(Duration::from_millis(300));
        let ending = Instant::now();
        kill_process(Pid::from_child(&here.child), signal).unwrap();
        let status = ended_within(&mut here.child, LIMIT);
        let took = ending.elapsed();
        kill_process(node, Signal::CONT).unwrap();
        assert!(took < AT_ONCE, "{signal:?}: {took:?}");
        assert_eq!(status.code(), Some(code), "{signal:?}");
    }
}

/// Nobody else keeps such a session in its mailbox: its server comes back by itself, and starts the node if
/// none runs, as the server of a session of Claude Code does.
#[test]
fn after_the_node_started_again_the_session_waits_for_mail_again() {
    let place = Place::new();
    let extension = StandIn::new("codex");
    let mut here = woken_by(&place, &extension);
    let mut api = other(&place);
    waits(&mut here, &mut api, Some(THREAD));
    api.end();
    let old = place.the_node();
    place.kill();
    poll_until("the session to start a node", || {
        place.nodes().iter().any(|node| *node != old)
    });
    let mut api = other(&place);
    listens(&mut api, "here");
    sends(&mut api, "here", "1");
    assert_eq!(asked(&extension, 2)[1], extension.got("wake", Some(THREAD)));
    assert_eq!(extension.versions(), 1);
}

/// It was woken, and has not listed yet. The node that starts again knows which mail it told about, and the
/// server knows that its session was woken: neither wakes it again before it has listed.
#[test]
fn a_session_that_was_woken_is_not_woken_again_after_the_node_started_again() {
    let place = Place::new();
    let extension = StandIn::new("codex");
    let mut here = woken_by(&place, &extension);
    let mut api = other(&place);
    waits(&mut here, &mut api, Some(THREAD));
    sends(&mut api, "here", "1");
    asked(&extension, 2);
    only_runs(&mut api, "here");
    api.end();
    place.kill();

    // Another session starts the node. This one comes back into its mailbox by itself, and goes on without
    // waiting for mail.
    let mut api = other(&place);
    only_runs(&mut api, "here");
    sends(&mut api, "here", "2");
    std::thread::sleep(NEVER);
    assert_eq!(extension.asked().len(), 2);
    let listed = calls(&mut here, "inbox", &json!({}), Some(THREAD));
    assert!(
        listed.contains("\"text\":\"1\"") && listed.contains("\"text\":\"2\""),
        "{listed}"
    );
    listens(&mut api, "here");
    std::thread::sleep(NEVER);
    assert_eq!(extension.asked().len(), 2, "what it has listed");
    sends(&mut api, "here", "3");
    asked(&extension, 3);
}

#[test]
fn a_session_that_got_another_name_is_woken_under_that() {
    let place = Place::new();
    let extension = StandIn::new("codex");
    let mut here = woken_by(&place, &extension);
    let mut api = other(&place);
    waits(&mut here, &mut api, Some(THREAD));
    let said = calls(&mut here, "rename", &json!({"name": "front"}), Some(THREAD));
    assert_eq!(said, "You are front.");
    listens(&mut api, "front");
    sends(&mut api, "front", "1");
    assert_eq!(asked(&extension, 2)[1], extension.got("wake", Some(THREAD)));
}

/// Codex names the conversation in each call. When a call names none, or two name different ones, bark does
/// not know which one to wake, and wakes none.
#[test]
fn a_session_whose_calls_do_not_name_one_conversation_is_not_woken() {
    const OTHER: &str = "01a2a98a-1401-72b2-8781-e1867bc7a7ed";
    const LETTERS: &str = "01a2a98a-1401-72b2-8781-e1867bc7a7$z";
    let unsure: [(&str, [Option<&str>; 2]); 5] = [
        ("none", [None, None]),
        (
            "no UUID",
            [Some("../../etc/passwd"), Some("../../etc/passwd")],
        ),
        ("no digits of one", [Some(LETTERS), Some(LETTERS)]),
        ("two", [Some(THREAD), Some(OTHER)]),
        ("one and then none", [Some(THREAD), None]),
    ];
    for (case, [first, second]) in unsure {
        let place = Place::new();
        let extension = StandIn::new("codex");
        let mut here = extension.session(&place, CODEX);
        calls(&mut here, "who", &json!({}), first);
        let mut api = other(&place);
        let is_named = first == Some(THREAD);
        if is_named {
            waits(&mut here, &mut api, first);
        }
        calls(&mut here, "who", &json!({}), second);
        // From then on nobody is promised that a message wakes it, also before one comes.
        nothing_wakes(&mut api, "here");
        sends(&mut api, "here", "1");
        std::thread::sleep(NEVER_YET);
        nothing_wakes(&mut api, "here");
        let wake_asked = extension.got("wake --ask", Some(THREAD));
        assert_eq!(
            extension.asked(),
            vec![wake_asked; usize::from(is_named)],
            "{case}"
        );
        assert_eq!(extension.versions(), usize::from(is_named), "{case}");
    }
}

/// An agent program whose calls name no conversation has one session for each server. Its extension gets no
/// `--thread`.
#[test]
fn an_agent_program_that_names_no_conversation_is_woken_without_one() {
    let place = Place::new();
    let extension = StandIn::new("claude");
    let mut here = extension.session(&place, "claude-code");
    // What it would name is not used.
    calls(&mut here, "who", &json!({}), Some(THREAD));
    let mut api = other(&place);
    waits(&mut here, &mut api, Some(THREAD));
    sends(&mut api, "here", "1");
    let got = [
        extension.got("wake --ask", None),
        extension.got("wake", None),
    ];
    assert_eq!(asked(&extension, 2), got);
}

/// Antigravity names the conversation in each call too, but keeps its server over all that a window has. So the
/// session is still one, and its extension knows by itself which conversation that has now.
#[test]
fn a_session_that_goes_on_with_another_conversation_over_the_same_server_is_still_woken() {
    let place = Place::new();
    let extension = StandIn::new("agy");
    let mut here = extension.session(&place, "antigravity-client");
    let mut api = other(&place);
    let mut looks = |conversation: &str, api: &mut Server| {
        poll_until_for("the session to wait for mail", ASKED_AGAIN, || {
            let meta = json!({"antigravity.google/root_conversation_id": conversation});
            let call = |tool: &str| json!({"name": tool, "arguments": {}, "_meta": meta});
            for tool in ["who", "inbox"] {
                let (text, failed) = here.made(call(tool));
                assert!(!failed, "{text}");
            }
            sees(api, "Your message wakes: here.")
        });
    };
    looks(THREAD, &mut api);
    sends(&mut api, "here", "1");
    let got = [
        extension.got("wake --ask", None),
        extension.got("wake", None),
    ];
    assert_eq!(asked(&extension, 2), got);
    looks("01a2a98a-1401-72b2-8781-e1867bc7a7ed", &mut api);
    sends(&mut api, "here", "2");
    assert_eq!(asked(&extension, 3)[2], extension.got("wake", None));
}

/// The hooks of Claude Code wake its sessions, and in pi something waits as they do. Of every other agent program it is
/// known with the answer of the extension, and nobody waits a minute for a hook.
#[test]
fn where_the_extension_wakes_nobody_it_is_known_at_once() {
    for (agent, client) in [("codex", CODEX), ("agy", "antigravity-client")] {
        let place = Place::new();
        let extension = StandIn::new(agent);
        extension.ends("ask", 1);
        let mut here = extension.session(&place, client);
        calls(&mut here, "who", &json!({}), Some(THREAD));
        poll_until_for("the answer of the extension", ASKED_AGAIN, || {
            !extension.asked().is_empty()
        });
        nothing_wakes(&mut other(&place), "here");
    }
}

/// It waits by itself, so any other answer than "turned off" says nothing about whether something wakes its session.
#[test]
fn where_something_else_wakes_only_a_no_of_its_user_is_known_at_once() {
    for (agent, client) in [
        ("pi", "pi"),
        ("opencode", "opencode"),
        ("hermes", "hermes-agent"),
    ] {
        for (code, is_off) in [(1, false), (2, false), (3, true)] {
            let place = Place::new();
            let extension = StandIn::new(agent);
            extension.ends("ask", code);
            let mut here = extension.session(&place, client);
            here.name();
            assert_eq!(asked(&extension, 1), [extension.got("wake --ask", None)]);
            let mut api = other(&place);
            if is_off {
                nothing_wakes(&mut api, "here");
            } else {
                std::thread::sleep(NEVER_YET);
                only_runs(&mut api, "here");
            }
        }
    }
}

/// Codex has the variables of the Claude Code that started it. Its user turned waking off, and `who` leaves that alone.
#[test]
fn only_claude_code_itself_hears_that_it_is_woken_in_a_terminal_only() {
    for (word, client, hears) in [("claude", "claude-code", true), ("codex", CODEX, false)] {
        let place = Place::new();
        let extension = StandIn::new(word);
        extension.ends("ask", 3);
        let mut here = extension.session_in_an_editor(&place, client);
        calls(&mut here, "who", &json!({}), Some(THREAD));
        let mut api = other(&place);
        nothing_wakes(&mut api, "here");
        let said = calls(&mut here, "who", &json!({}), Some(THREAD));
        assert_eq!(
            said.contains("Nothing wakes you"),
            hears,
            "{client}: {said}"
        );
        // Another one, which only sends.
        let mut sends = extension.session_in_an_editor(&place, client);
        calls(&mut sends, "inbox", &json!({}), Some(THREAD));
        nothing_wakes(&mut api, "here, here-2");
        let to_api = json!({"to": "api", "text": "hello"});
        let said = calls(&mut sends, "send", &to_api, Some(THREAD));
        assert_eq!(
            said.contains("Nothing wakes you"),
            hears,
            "{client}: {said}"
        );
    }
}

/// An agent program that bark does not know has no extension that bark could name.
#[test]
fn a_session_of_an_unknown_agent_program_asks_no_extension() {
    let place = Place::new();
    let extension = StandIn::new("codex");
    let mut here = extension.session(&place, "codex");
    calls(&mut here, "who", &json!({}), Some(THREAD));
    let mut api = other(&place);
    sends(&mut api, "here", "1");
    std::thread::sleep(NEVER_YET);
    only_runs(&mut api, "here");
    assert_eq!(extension.versions(), 0);
}

/// The request names no mailbox: the node takes the one of the process that asks. So another process of
/// the same user, which may connect to the node, cannot wait for the mail of a session.
#[test]
fn another_process_cannot_wait_for_the_mail_of_a_session() {
    let place = Place::new();
    let mut web = Server::ready(&place, "/src/web");
    assert_eq!(web.name(), "web");
    let mut node = UnixStream::connect(place.folders.socket()).unwrap();
    node.set_read_timeout(Some(LIMIT)).unwrap();
    node.write_all(b"\"wait_for_mail\"\n").unwrap();
    let mut said = String::new();
    BufReader::new(&node).read_line(&mut said).unwrap();
    assert_eq!(
        said,
        "{\"failed\":\"no session of this process has a mailbox\"}\n"
    );
    let mut api = other(&place);
    only_runs(&mut api, "web");
}

/// Every session asks the extension of its agent program whether it wakes. None of this bark's does by itself:
/// they say so at once, those that know the question with 3, and do nothing for it.
#[test]
fn the_extensions_of_this_bark_say_at_once_that_they_do_not_wake() {
    for agent in ["claude", "codex", "agy", "pi", "opencode", "hermes"] {
        let home = tempfile::tempdir().unwrap();
        let mut asks = Command::new(extension(agent));
        asks.args(["--bark", BARK, "wake", "--ask"]);
        if agent != "agy" {
            // As bark asks: it knows no conversation of an Antigravity window.
            asks.args(["--thread", THREAD]);
        }
        asks.env_clear().env("HOME", home.path()).current_dir(&home);
        // It may look there for what it keeps of a session, and not in the folder of whoever runs the tests.
        asks.env("BARK_RUNTIME_DIR", home.path().join("run"));
        let started = Instant::now();
        let said = run(&mut asks);
        let took = started.elapsed();
        assert!(took < Duration::from_secs(5), "{agent}: {took:?}");
        let expected = if ["codex", "agy"].contains(&agent) {
            3
        } else {
            1
        };
        assert_eq!(said.status.code(), Some(expected), "{agent}");
        let left = std::fs::read_dir(&home).unwrap().count();
        assert_eq!(left, 0, "{agent}");
    }
}

/// The whole way, with the real extension for Codex and only a stand-in for `codex` itself: the server gets no
/// more of the environment than Codex gives it. Turning waking off holds for a session that is open.
#[test]
fn mail_puts_one_line_into_the_session_of_codex_until_its_user_turns_that_off() {
    let place = Place::new();
    let program = beside(&["codex"]);
    let home = tempfile::tempdir().unwrap();
    let codex = home.path().join(".codex");
    std::fs::create_dir(&codex).unwrap();
    let switch = |on: bool| {
        std::fs::write(codex.join("bark.toml"), format!("wake = {on}\n")).unwrap();
    };
    switch(true);
    let bin = home.path().join("bin");
    std::fs::create_dir(&bin).unwrap();
    // The line itself has no end of a line in it.
    let keeps = "#!/bin/sh\nprintf '%s ' \"$@\" >> \"$HOME/calls\"; echo >> \"$HOME/calls\"\n";
    write_program(&bin.join("codex"), keeps);
    let calls = || {
        let calls = std::fs::read_to_string(home.path().join("calls")).unwrap_or_default();
        calls.lines().map(str::to_owned).collect::<Vec<_>>()
    };
    let folder = place.folders.data.with_file_name("here");
    std::fs::create_dir_all(&folder).unwrap();
    let mut command = Command::new(program.path().join("bark"));
    command.arg("mcp").env_clear().envs(place.environment());
    command.env("HOME", home.path()).current_dir(&folder);
    command.env("PATH", format!("{}:/usr/bin:/bin", bin.display()));
    let mut here = Server::run(command);
    here.initialize_as(json!({"name": CODEX, "version": "0.180.0"}), "2025-11-25");
    standin::calls(&mut here, "who", &json!({}), Some(THREAD));
    let mut api = other(&place);
    waits(&mut here, &mut api, Some(THREAD));
    assert!(
        calls().is_empty(),
        "whether it would is asked without Codex"
    );

    sends(&mut api, "here", "zebra");
    poll_until("the line for the session", || calls().len() == 1);
    let line = calls().remove(0);
    let starts = format!("queue --thread {THREAD} --message This line is from bark");
    assert!(line.starts_with(&starts), "{line}");
    assert!(!line.contains("zebra") && !line.contains("api"), "{line}");
    let inbox = |here: &mut Server| standin::calls(here, "inbox", &json!({}), Some(THREAD));
    let listed = inbox(&mut here);
    assert!(listed.contains("zebra"), "{listed}");
    listens(&mut api, "here");
    sends(&mut api, "here", "3");
    poll_until("the next line", || calls().len() == 2);
    assert_eq!(calls(), [line.clone(), line], "the same line each time");

    inbox(&mut here);
    listens(&mut api, "here");
    switch(false);
    sends(&mut api, "here", "4");
    nothing_wakes(&mut api, "here");
    std::thread::sleep(NEVER_YET);
    assert_eq!(calls().len(), 2, "it was turned off");
}

/// The agent program closes a session, or ends it with a signal, while its extension is about to wake it. The
/// session that comes back has not heard of that mail, so it is woken for it.
#[test]
fn a_wake_that_was_cut_off_is_made_up_for_when_the_session_comes_back() {
    type End = fn(&mut Server);
    let closes: End = |here| drop(here.input.take());
    let terminates: End = |here| {
        kill_process(Pid::from_child(&here.child), Signal::TERM).unwrap();
    };
    for (case, end) in [("closed", closes), ("ended with a signal", terminates)] {
        let place = Place::new();
        let extension = StandIn::new("codex");
        let mut here = woken_by(&place, &extension);
        let mut api = other(&place);
        waits(&mut here, &mut api, Some(THREAD));
        extension.hangs(true);
        sends(&mut api, "here", "1");
        poll_until("the extension to hang", || extension.hanging().is_some());
        end(&mut here);
        ended_within(&mut here.child, LIMIT);
        extension.hangs(false);

        let mut here = woken_by(&place, &extension);
        poll_until_for("the session to be woken", ASKED_AGAIN, || {
            let is_woken = extension.asked().len() == 4;
            if !is_woken {
                calls(&mut here, "who", &json!({}), Some(THREAD));
            }
            is_woken
        });
        let ask = extension.got("wake --ask", Some(THREAD));
        let wake = extension.got("wake", Some(THREAD));
        let all = [ask.clone(), wake.clone(), ask, wake];
        assert_eq!(extension.asked(), all, "{case}");
        // Once: it has heard now.
        only_runs(&mut api, "here");
        std::thread::sleep(NEVER);
        assert_eq!(extension.asked().len(), 4, "{case}");
    }
}

/// A list from before the wake says nothing about the mail that woke the session.
#[test]
fn a_session_that_had_listed_before_it_was_woken_is_woken_once() {
    let place = Place::new();
    let extension = StandIn::new("codex");
    let mut here = woken_by(&place, &extension);
    let mut api = other(&place);
    waits(&mut here, &mut api, Some(THREAD));
    calls(&mut here, "inbox", &json!({}), Some(THREAD));
    sends(&mut api, "here", "1");
    asked(&extension, 2);
    only_runs(&mut api, "here");
    sends(&mut api, "here", "2");
    std::thread::sleep(NEVER);
    assert_eq!(extension.asked().len(), 2);
}

/// One message that was fetched by its id is not the list: the others still wait, and the session was told of them.
#[test]
fn a_message_that_is_fetched_by_its_id_does_not_count_as_a_list() {
    let place = Place::new();
    let extension = StandIn::new("codex");
    let mut here = woken_by(&place, &extension);
    let mut api = other(&place);
    waits(&mut here, &mut api, Some(THREAD));
    let said = api.works("send", json!({"to": "here", "text": "1"}));
    let id = said.rsplit(' ').next().unwrap();
    asked(&extension, 2);
    only_runs(&mut api, "here");
    let one = calls(&mut here, "inbox", &json!({"id": id}), Some(THREAD));
    assert!(one.contains("\"text\":\"1\""), "{one}");
    sends(&mut api, "here", "2");
    std::thread::sleep(NEVER);
    assert_eq!(
        extension.asked().len(),
        2,
        "it was woken and has not listed"
    );
    calls(&mut here, "inbox", &json!({}), Some(THREAD));
    listens(&mut api, "here");
    sends(&mut api, "here", "3");
    asked(&extension, 3);
}

/// The one that has to act is woken, and the other one is told of it with the next message that wakes it.
#[test]
fn a_copy_does_not_wake_and_the_next_message_does() {
    let place = Place::new();
    let extension = StandIn::new("codex");
    let mut here = woken_by(&place, &extension);
    let mut api = other(&place);
    waits(&mut here, &mut api, Some(THREAD));
    let said = api.works("send", json!({"to": "api", "copy": "here", "text": "1"}));
    assert!(said.contains("It does not wake here:"), "{said}");
    std::thread::sleep(NEVER);
    assert_eq!(extension.asked().len(), 1, "only whether it wakes");
    api.works("send", json!({"to": "here", "copy": ["api"], "text": "2"}));
    asked(&extension, 2);
    let listed = calls(&mut here, "inbox", &json!({}), Some(THREAD));
    let listed: Value = serde_json::from_str(&listed).unwrap();
    let quiet = |at: usize| listed["messages"][at]["no_hurry"].as_bool();
    assert_eq!([quiet(0), quiet(1)], [Some(true), None]);
}

/// Only a server whose extension wakes has anything to end before itself. Every other one leaves the signals as
/// whoever started it has set them: ignored with `nohup`, for one.
#[test]
fn a_server_that_wakes_nobody_leaves_the_signals_as_they_were() {
    for (signal, _) in ENDS {
        let place = Place::new();
        let mut web = Server::ready(&place, "/src/web");
        assert_eq!(web.name(), "web");
        kill_process(Pid::from_child(&web.child), signal).unwrap();
        let status = ended_within(&mut web.child, LIMIT);
        assert_eq!(status.signal(), Some(signal.as_raw()), "{signal:?}");
    }
    let place = Place::new();
    let mut command = Command::new("sh");
    command.args(["-c", "trap '' HUP INT; exec \"$0\" mcp", BARK]);
    command.envs(place.environment());
    server::as_claude(&mut command, "cli", "/src/web");
    let mut web = Server::session(command);
    assert_eq!(web.name(), "web");
    for signal in [Signal::HUP, Signal::INT] {
        kill_process(Pid::from_child(&web.child), signal).unwrap();
        std::thread::sleep(Duration::from_millis(200));
        assert_eq!(web.name(), "web", "{signal:?}");
    }
}
