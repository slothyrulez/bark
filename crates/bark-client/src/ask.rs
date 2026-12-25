//! A question to another program: an extension, or the agent program that an extension knows. Neither may
//! hold up bark, whatever it does.

use std::io::{ErrorKind, Read as _};
use std::os::unix::process::CommandExt as _;
use std::process::{Command, Stdio};
use std::sync::mpsc::channel;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use rustix::process::{Pid, Signal, kill_process_group};

/// After the program has ended, for what it printed last.
const GRACE: Duration = Duration::from_secs(1);
const INTERVAL: Duration = Duration::from_millis(10);

/// What a program printed, as far as it was kept, and whether it ended with 0.
#[derive(Debug)]
pub struct Answer {
    pub said: String,
    pub well: bool,
}

/// Why there is no answer.
#[derive(Debug, PartialEq, Eq)]
pub enum Unanswered {
    /// There is no such program.
    Missing,
    Unstarted,
    /// It did not end in time, and was ended.
    Silent,
}

/// Runs the program and gives what it printed. It gets no input, what it writes about errors is dropped, and
/// at most `most` bytes of the rest are kept. When it has ended, or when `patience` is over, it is killed with
/// all that it started: a child may hold its output open.
pub fn ask(command: &mut Command, patience: Duration, most: usize) -> Result<Answer, Unanswered> {
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        // A group of its own, so that its children end with it.
        .process_group(0);
    let mut child = command.spawn().map_err(|error| match error.kind() {
        ErrorKind::NotFound => Unanswered::Missing,
        _ => Unanswered::Unstarted,
    })?;
    let kept = Arc::new(Mutex::new(Vec::new()));
    let (done, read) = channel();
    let (output, keeps) = (child.stdout.take(), Arc::clone(&kept));
    std::thread::spawn(move || {
        let mut part = [0; 4096];
        let mut output = output;
        // To its end also when enough is kept: a program that cannot write does not end.
        while let Some(Ok(length @ 1..)) = output.as_mut().map(|output| output.read(&mut part)) {
            if let Ok(mut kept) = keeps.lock() {
                let room = most.saturating_sub(kept.len());
                kept.extend_from_slice(&part[..length.min(room)]);
            }
        }
        let _ = done.send(());
    });
    let until = Instant::now() + patience;
    let ended = loop {
        match child.try_wait() {
            Ok(None) if Instant::now() < until => std::thread::sleep(INTERVAL),
            Ok(ended) => break ended,
            Err(_) => break None,
        }
    };
    let _ = kill_process_group(Pid::from_child(&child), Signal::KILL);
    let _ = child.wait();
    let ended = ended.ok_or(Unanswered::Silent)?;
    // Not for ever: a child that left the group may still hold the output.
    let _ = read.recv_timeout(GRACE);
    let said = kept
        .lock()
        .map(|kept| String::from_utf8_lossy(&kept).into_owned());
    Ok(Answer {
        said: said.unwrap_or_default(),
        well: ended.success(),
    })
}
