//! What bark sees of another process, and who had a mailbox, as it is kept for longer than the system may run.

use std::ffi::OsString;
use std::io::Read as _;
use std::process::{Command, Stdio};

use bark_client::{Holder, Process};

fn process(pid: u32) -> Process {
    Process::with(pid.try_into().unwrap()).unwrap()
}

#[test]
fn it_says_what_a_process_was_started_with() {
    let own: Vec<OsString> = std::env::args_os().collect();
    assert_eq!(process(std::process::id()).arguments(), Some(own));

    let given = ["-c", "echo; read line; exit 0", "", "two words", "ü=\n"];
    let mut other = Command::new("sh")
        .args(given)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let it = process(other.id());
    // Until it says something it may not be `sh` yet.
    let mut said = [0];
    other
        .stdout
        .as_mut()
        .unwrap()
        .read_exact(&mut said)
        .unwrap();
    let all = it.arguments().unwrap();
    assert_eq!(all[0], "sh");
    if cfg!(target_os = "macos") {
        // Without the empty one, and perhaps with a variable of its environment instead. What that says stays
        // out of the output of a test too.
        let (its, more) = all[1..].split_at(given.len() - 1);
        let expected: Vec<_> = given.into_iter().filter(|it| !it.is_empty()).collect();
        assert_eq!(its, expected);
        let is_variable = |it: &OsString| it.to_string_lossy().contains('=');
        assert!(more.len() <= 1 && more.iter().all(is_variable));
    } else {
        assert_eq!(all[1..], given);
    }

    drop(other.stdin.take());
    other.wait().unwrap();
    assert_eq!(it.arguments(), None);
    assert!(!it.reads_a_terminal() || cfg!(target_os = "macos"));
}

#[test]
fn a_process_with_the_same_pid_is_another_one() {
    let mut it = own();
    it.started += 1;
    assert_eq!(it.arguments(), None);
}

fn own() -> Process {
    process(std::process::id())
}

fn holder() -> Holder {
    Holder {
        session: Process {
            pid: 7,
            started: 70,
        },
        server: Some(own()),
        parent: Some(Process {
            pid: 6,
            started: 60,
        }),
    }
}

#[test]
fn a_holder_that_was_stored_is_the_same_one() {
    let without = Holder {
        server: None,
        parent: None,
        ..holder()
    };
    for holder in [holder(), without, Holder::ENDED] {
        assert_eq!(Holder::restored(&holder.stored()), Some(holder));
    }
    assert!(!Process::ENDED.runs());
}

/// Its pid and its start time may be those of another one by now.
#[test]
#[cfg(target_os = "linux")]
fn a_holder_from_before_the_system_started_again_has_ended() {
    let this = std::fs::read_to_string("/proc/sys/kernel/random/boot_id").unwrap();
    let stored = holder().stored();
    assert!(stored.contains(this.trim()), "{stored}");
    let earlier = stored.replace(this.trim(), "4f6147ba-6f13-414e-a419-1c06737b3e29");
    assert_eq!(Holder::restored(&earlier), Some(Holder::ENDED));
}

/// Otherwise every session that runs through an update would lose its mailbox.
#[test]
fn a_holder_that_an_older_bark_stored_counts_as_from_this_start() {
    let Process { pid, started } = own();
    let older = format!(r#"{{"pid":{pid},"started":{started}}}"#);
    let older = Holder::restored(&older).unwrap();
    let Holder {
        session,
        server,
        parent,
    } = older;
    assert_eq!((session, server, parent), (own(), None, None));
}

/// The node gives the mailbox of a conversation to the next session only then.
#[test]
fn a_session_follows_one_of_the_same_parent_or_one_that_has_ended_or_whose_parent_has() {
    let runs = own();
    let other = Process::parent(runs.pid).unwrap();
    let gone = Process::ENDED;
    let of = |session, parent| Holder {
        session,
        server: None,
        parent,
    };
    let next = |parent| of(runs, parent);
    for (last, next, follows) in [
        (of(runs, Some(other)), next(Some(other)), true),
        (of(runs, Some(other)), next(Some(runs)), false),
        (of(runs, Some(gone)), next(Some(runs)), true),
        (of(gone, Some(other)), next(Some(runs)), true),
        // Who started one of them could not be read, or it does not stand for a conversation.
        (of(gone, None), next(Some(runs)), false),
        (of(gone, Some(gone)), next(None), false),
        (of(gone, None), next(None), false),
    ] {
        assert_eq!(last.is_followed_by(next), follows, "{last:?} {next:?}");
    }
}

/// It may be long until it asks for its mailbox. By then the next one may have it. On a Mac start times are whole seconds,
/// so of two with the same one the higher id is the later one: the system counts upwards.
#[test]
fn a_session_that_was_started_before_another_one_does_not_follow_it() {
    let at = |(started, pid)| Holder {
        session: Process { pid, started },
        server: None,
        parent: Some(own()),
    };
    for (last, next, follows) in [
        ((70, 7), (71, 8), true),
        ((71, 8), (70, 7), false),
        ((70, 7), (70, 8), true),
        ((70, 8), (70, 7), false),
        // The ids began anew.
        ((70, 8), (71, 7), true),
        ((71, 7), (70, 8), false),
    ] {
        assert_eq!(
            at(last).is_followed_by(at(next)),
            follows,
            "{last:?} {next:?}"
        );
    }
}

#[test]
fn what_is_no_holder_is_none() {
    for text in ["", "{}", r#"{"pid":1}"#, "ended"] {
        assert_eq!(Holder::restored(text), None, "{text}");
    }
}

/// Only what the system says counts. One that runs must never be taken for one that has ended.
#[test]
fn a_process_has_ended_when_it_is_gone_or_another_one_has_its_number() {
    assert!(!own().has_ended());
    assert!(Process::ENDED.has_ended());
    let earlier = Process {
        started: own().started - 1,
        ..own()
    };
    assert!(earlier.has_ended());
    let mut child = Command::new("sleep").arg("60").spawn().unwrap();
    let its = process(child.id());
    assert!(!its.has_ended() && !Process::is_gone(its.pid));
    child.kill().unwrap();
    // Nobody has asked yet how it ended.
    let since = std::time::Instant::now();
    while !its.has_ended() {
        assert!(since.elapsed().as_secs() < 10, "it is still there");
        std::thread::yield_now();
    }
    assert!(Process::is_gone(its.pid));
    child.wait().unwrap();
    assert!(its.has_ended() && Process::is_gone(its.pid));
}

/// The system says 0 for one that it cannot name here, as from another container.
#[test]
fn of_what_is_no_process_nobody_knows_whether_it_is_gone() {
    for pid in [0, -1, i32::MIN] {
        assert!(!Process::is_gone(pid), "{pid}");
    }
}
