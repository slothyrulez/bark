//! A process, as it is kept for longer than the system may run.

use bark_client::Process;

fn own() -> Process {
    Process::with(std::process::id().cast_signed()).unwrap()
}

#[test]
fn a_process_that_was_stored_is_the_same_one() {
    let stored = own().stored();
    assert_eq!(Process::restored(&stored), Some(own()));
    assert_eq!(own().stored(), stored);
}

/// Its pid and its start time may be those of another one by now.
#[test]
#[cfg(target_os = "linux")]
fn a_process_from_before_the_system_started_again_has_ended() {
    let this = std::fs::read_to_string("/proc/sys/kernel/random/boot_id").unwrap();
    let stored = own().stored();
    assert!(stored.contains(this.trim()), "{stored}");
    let earlier = stored.replace(this.trim(), "4f6147ba-6f13-414e-a419-1c06737b3e29");
    let earlier = Process::restored(&earlier).unwrap();
    assert_ne!(earlier, own());
    assert!(!earlier.runs());
}

/// Otherwise every session that runs through an update would lose its mailbox.
#[test]
fn a_process_that_an_older_bark_stored_counts_as_from_this_start() {
    let Process { pid, started } = own();
    let older = format!(r#"{{"pid":{pid},"started":{started}}}"#);
    let older = Process::restored(&older).unwrap();
    assert_eq!(older, own());
    assert!(older.runs());
}

#[test]
fn what_is_no_process_is_none() {
    for text in ["", "{}", r#"{"pid":1}"#, "ended"] {
        assert_eq!(Process::restored(text), None, "{text}");
    }
    assert!(!Process::ENDED.runs());
    assert_eq!(
        Process::restored(&Process::ENDED.stored()),
        Some(Process::ENDED)
    );
}
