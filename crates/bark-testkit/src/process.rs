//! Waiting for a process, against a deadline: a test that hangs does not say what is wrong.

use std::io::{Read, Write as _};
use std::path::Path;
use std::process::{Child, Command, ExitStatus, Output, Stdio};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use crate::wait::INTERVAL;

/// How long a test waits for a process: for its end, for a line or for an answer. Long enough for one
/// that has a pause of its own, on a busy machine.
pub const LIMIT: Duration = Duration::from_secs(20);

/// Writes a program that the test starts later. Another process does it: whatever the tests beside it
/// start at that moment would keep the file open, and Linux starts no file that somebody writes to.
#[track_caller]
pub fn write_program(to: &Path, text: &str) {
    let mut sh = Command::new("sh");
    sh.args(["-c", r#"cat > "$0" && chmod 755 "$0""#]).arg(to);
    let mut sh = sh.stdin(Stdio::piped()).spawn().unwrap();
    let mut stdin = sh.stdin.take().unwrap();
    stdin.write_all(text.as_bytes()).unwrap();
    drop(stdin);
    assert!(ended(&mut sh).success(), "{}", to.display());
}

/// The same with a copy.
#[track_caller]
pub fn copy_program(from: &Path, to: &Path) {
    let copied = run(Command::new("cp").args([from, to]));
    assert!(copied.status.success(), "{}", to.display());
}

/// [`Command::output`], but not for ever.
#[track_caller]
pub fn run(command: &mut Command) -> Output {
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    output(command.spawn().unwrap())
}

/// [`Child::wait_with_output`], but not for ever.
#[track_caller]
pub fn output(mut child: Child) -> Output {
    let (stdout, stderr) = (read(child.stdout.take()), read(child.stderr.take()));
    let status = ended(&mut child);
    let all = |from: Receiver<Vec<u8>>| {
        let read = from.recv_timeout(LIMIT);
        read.expect("the process ended, but something else holds its output open")
    };
    Output {
        status,
        stdout: all(stdout),
        stderr: all(stderr),
    }
}

/// [`Child::wait`], but not for ever.
#[track_caller]
pub fn ended(child: &mut Child) -> ExitStatus {
    ended_within(child, LIMIT)
}

/// [`ended`], with its own limit. A process that is still there then is killed.
#[track_caller]
pub fn ended_within(child: &mut Child, limit: Duration) -> ExitStatus {
    drop(child.stdin.take());
    let until = Instant::now() + limit;
    loop {
        if let Some(status) = child.try_wait().unwrap() {
            return status;
        }
        if Instant::now() >= until {
            child.kill().unwrap();
            child.wait().unwrap();
            panic!("process {} did not end within {limit:?}", child.id());
        }
        std::thread::sleep(INTERVAL);
    }
}

/// All that comes from there, read on a thread of its own, because a full pipe holds a process up.
fn read(from: Option<impl Read + Send + 'static>) -> Receiver<Vec<u8>> {
    let (sender, all) = channel();
    std::thread::spawn(move || {
        let mut bytes = Vec::new();
        if let Some(mut from) = from {
            from.read_to_end(&mut bytes).unwrap();
        }
        let _ = sender.send(bytes);
    });
    all
}
