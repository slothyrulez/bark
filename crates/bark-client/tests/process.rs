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
