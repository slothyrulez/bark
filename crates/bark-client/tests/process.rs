//! Who had a mailbox, as it is kept for longer than the system may run.

use bark_client::{Holder, Process};

fn own() -> Process {
    Process::with(std::process::id().cast_signed()).unwrap()
}

fn holder() -> Holder {
    Holder {
        session: Process {
            pid: 7,
            started: 70,
        },
        server: Some(own()),
    }
}

#[test]
fn a_holder_that_was_stored_is_the_same_one() {
    let without = Holder {
        server: None,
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
    assert_eq!((older.session, older.server), (own(), None));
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
    let mut child = std::process::Command::new("sleep")
        .arg("60")
        .spawn()
        .unwrap();
    let its = Process::with(child.id().cast_signed()).unwrap();
    assert!(!its.has_ended());
    child.kill().unwrap();
    // Nobody has asked yet how it ended. A Mac may not say so before that.
    let since = std::time::Instant::now();
    while cfg!(target_os = "linux") && !its.has_ended() {
        assert!(since.elapsed().as_secs() < 10, "it is still there");
        std::thread::yield_now();
    }
    child.wait().unwrap();
    assert!(its.has_ended());
}
