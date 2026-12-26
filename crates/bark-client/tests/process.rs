//! What bark sees of another process.

use std::ffi::OsString;
use std::io::Read as _;
use std::process::{Command, Stdio};

use bark_client::Process;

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
    let mut it = process(std::process::id());
    it.started += 1;
    assert_eq!(it.arguments(), None);
}
