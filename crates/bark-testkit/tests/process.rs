//! Waiting for a process: how it ended and what it said, and never for ever.

use std::process::Command;
use std::time::{Duration, Instant};

use bark_testkit::process::{ended_within, run};

fn sh(script: &str) -> Command {
    let mut command = Command::new("sh");
    command.args(["-c", script]);
    command
}

#[test]
fn it_says_how_a_process_ended_and_what_it_said() {
    // More than a pipe holds, so somebody has to read while it runs.
    let ran = run(&mut sh("head -c 200000 /dev/zero; echo why >&2; exit 3"));
    assert_eq!(ran.status.code(), Some(3));
    assert_eq!(ran.stdout.len(), 200_000);
    assert_eq!(ran.stderr, b"why\n");
}

#[test]
fn a_process_that_does_not_end_is_killed_and_named() {
    let started = Instant::now();
    let mut child = Command::new("sleep").arg("60").spawn().unwrap();
    let failed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        ended_within(&mut child, Duration::from_millis(50))
    }));
    let message = *failed.unwrap_err().downcast::<String>().unwrap();
    let id = child.id();
    assert_eq!(message, format!("process {id} did not end within 50ms"));
    assert!(child.try_wait().unwrap().is_some(), "it is gone");
    assert!(started.elapsed() < Duration::from_secs(2), "promptly");
}
