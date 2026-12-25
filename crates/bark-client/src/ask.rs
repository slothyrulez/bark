//! A question to another program: an extension, or the agent program that an extension knows. Neither may
//! hold up bark, whatever it does.

use std::io::{ErrorKind, Read};
use std::os::unix::process::CommandExt as _;
use std::process::{Command, Stdio};
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use rustix::process::{Pid, Signal, kill_process_group};

/// After the program was killed, for its end. And after that, for what it printed last.
const GRACE: Duration = Duration::from_secs(1);
const INTERVAL: Duration = Duration::from_millis(10);

/// What a program printed, as far as it was kept, and whether it ended with 0.
#[derive(Debug)]
pub struct Answer {
    pub said: String,
    /// What it wrote about errors. Often with a path or a value in it: for telling one failure from another, not
    /// for showing.
    pub aside: String,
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

/// Runs the program and gives what it printed. It gets no input, and at most `most` bytes are kept of each of its
/// two outputs. When it has ended, or when `patience` is over, it is killed, and with it what it started and left
/// in its group: a child may hold its output open. A child that moved to a group of its own stays. So the answer
/// comes at the latest two seconds after `patience`, whatever the program does.
pub fn ask(command: &mut Command, patience: Duration, most: usize) -> Result<Answer, Unanswered> {
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        // A group of its own, so that its children end with it.
        .process_group(0);
    let mut child = command.spawn().map_err(|error| match error.kind() {
        ErrorKind::NotFound => Unanswered::Missing,
        _ => Unanswered::Unstarted,
    })?;
    let (said, aside) = (
        keep(child.stdout.take(), most),
        keep(child.stderr.take(), most),
    );
    let until = Instant::now() + patience;
    let ended = loop {
        match child.try_wait() {
            Ok(None) if Instant::now() < until => std::thread::sleep(INTERVAL),
            Ok(ended) => break ended,
            Err(_) => break None,
        }
    };
    // The group first, for its children. Then the program by itself: it may have left the group.
    let _ = kill_process_group(Pid::from_child(&child), Signal::KILL);
    let _ = child.kill();
    // Not for ever either: a program that runs as somebody else is not ended by this, and is left then.
    let until = Instant::now() + GRACE;
    while matches!(child.try_wait(), Ok(None)) && Instant::now() < until {
        std::thread::sleep(INTERVAL);
    }
    let ended = ended.ok_or(Unanswered::Silent)?;
    // Not for ever: a child that left the group may still hold an output.
    let until = Instant::now() + GRACE;
    let text = |(kept, read): Kept| {
        let _ = read.recv_timeout(until.saturating_duration_since(Instant::now()));
        let kept = kept.lock();
        kept.map(|kept| String::from_utf8_lossy(&kept).into_owned())
            .unwrap_or_default()
    };
    Ok(Answer {
        said: text(said),
        aside: text(aside),
        well: ended.success(),
    })
}

/// What was read so far, and the news that there is no more.
type Kept = (Arc<Mutex<Vec<u8>>>, Receiver<()>);

/// Reads an output to its end, also when enough is kept: a program that cannot write does not end.
fn keep(output: Option<impl Read + Send + 'static>, most: usize) -> Kept {
    let kept = Arc::new(Mutex::new(Vec::new()));
    let (done, read) = channel();
    let keeps = Arc::clone(&kept);
    std::thread::spawn(move || {
        let mut part = [0; 4096];
        let mut output = output;
        while let Some(Ok(length @ 1..)) = output.as_mut().map(|output| output.read(&mut part)) {
            if let Ok(mut kept) = keeps.lock() {
                let room = most.saturating_sub(kept.len());
                kept.extend_from_slice(&part[..length.min(room)]);
            }
        }
        let _ = done.send(());
    });
    (kept, read)
}
