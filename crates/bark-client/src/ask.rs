//! A question to another program: an extension, or the agent program that an extension knows. Neither may
//! hold up bark, whatever it does.

use std::io::{ErrorKind, Read};
use std::os::unix::process::CommandExt as _;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use rustix::process::{Pid, Signal, kill_process_group};

/// After the program was killed, for its end. Or after it ended by itself, for what it printed last.
const GRACE: Duration = Duration::from_secs(1);
const INTERVAL: Duration = Duration::from_millis(10);

/// How much later than its `patience` the answer of [`ask`] comes at the latest: `GRACE`, and half a second for
/// the steps between.
pub const ASK_SLACK: Duration = GRACE.saturating_add(Duration::from_millis(500));

/// How long bark waits for an extension to say how its agent program is set up, which is `state`. For that
/// the extension asks its agent program, each time with a patience of its own. All of them together, each
/// with [`ASK_SLACK`], must be over within [`STATE_WITHIN`]: an extension of this repository checks that
/// with [`state_fits`] when it is built.
pub const STATE_PATIENCE: Duration = Duration::from_secs(10);

/// How long bark waits for an extension to say whether it would wake a session, which is `wake --ask`.
pub const WOULD_WAKE_PATIENCE: Duration = Duration::from_secs(5);
/// And to wake one, which is `wake`. As long as for `state`: it asks its agent program too.
pub const WAKE_PATIENCE: Duration = Duration::from_secs(10);

/// How long an extension may take for `state` at most, as the page for extensions says: a second less than
/// bark waits, for the start of the extension itself.
pub const STATE_WITHIN: Duration = STATE_PATIENCE.saturating_sub(Duration::from_secs(1));

/// How much of one file of its agent program an extension reads for `state`, in bytes. How long a file takes
/// goes by what it holds, not by its length: more than this was seen to take longer than bark waits. What
/// `setup` reads may be longer, since nobody waits there with a limit, and a file of the user that is
/// refused is worse than a run that takes a while.
pub const STATE_READS: u64 = 4 * 1024 * 1024;

/// Whether the questions of `state` to the agent program, which have these limits of time, are over within
/// [`STATE_WITHIN`], each with [`ASK_SLACK`]. What else `state` does, such as reading files, has what is left.
pub const fn state_fits(limits: &[Duration]) -> bool {
    let mut all = Duration::ZERO;
    let mut next = 0;
    while next < limits.len() {
        all = all.saturating_add(limits[next]).saturating_add(ASK_SLACK);
        next += 1;
    }
    all.as_nanos() <= STATE_WITHIN.as_nanos()
}

/// What a program printed, as far as it was kept, and how it ended.
#[derive(Debug)]
pub struct Answer {
    pub said: String,
    /// What it wrote about errors. Often with a path or a value in it: for telling one failure from another, not
    /// for showing.
    pub aside: String,
    pub well: bool,
    /// The number that it ended with. None if something ended it.
    pub code: Option<i32>,
    /// It printed more than was kept. `said` is then only the start, and may end in the middle of a line.
    pub cut: bool,
    /// The same for `aside`: its last line, where many programs say what was wrong, may be gone.
    pub aside_cut: bool,
}

impl Answer {
    /// What it printed, line by line. Not a last line that was cut: its start may read as something else,
    /// as `2.1.7` of `2.1.77`.
    pub fn lines(&self) -> impl Iterator<Item = &str> {
        let whole = match self.cut {
            // After the last line end stands the start of a line, or nothing.
            true => self.said.rsplit_once('\n').map_or("", |(whole, _)| whole),
            false => &self.said,
        };
        whole.lines()
    }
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

impl Unanswered {
    /// For `state`, of an agent program that was found. So what is missing is the program that it is written for.
    pub fn word(&self) -> &'static str {
        match self {
            Self::Missing | Self::Unstarted => "does not start",
            Self::Silent => "does not answer",
        }
    }
}

/// Why an agent program that was found names no version.
pub struct NoVersion {
    /// For `state`.
    pub word: &'static str,
    /// What it printed, if it printed anything.
    pub said: String,
}

/// The version of an agent program for `state`. `command` asks for it, and `find` takes it from the line that the program has
/// for it, as a whole: a number somewhere in what it prints may be anything.
pub fn version_of(
    command: &mut Command,
    patience: Duration,
    most: usize,
    find: impl FnOnce(&Answer) -> Option<&str>,
) -> Result<String, NoVersion> {
    let answer = ask(command, patience, most).map_err(|why| NoVersion {
        word: why.word(),
        said: String::new(),
    })?;
    match find(&answer) {
        Some(version) => Ok(version.into()),
        None => Err(NoVersion {
            word: "says nothing",
            said: answer.said,
        }),
    }
}

/// Runs the program and gives what it printed. It gets no input, and at most `most` bytes are kept of each of its
/// two outputs. When it has ended, or when `patience` is over, it is killed, and with it what it started and left
/// in its group: a child may hold its output open. A child that moved to a group of its own stays. So the answer
/// comes at the latest [`ASK_SLACK`] after `patience`, whatever the program does.
pub fn ask(command: &mut Command, patience: Duration, most: usize) -> Result<Answer, Unanswered> {
    ask_while(command, patience, most, &|| true)
}

/// As [`ask`], and only while `goes_on` says so: when whoever asks ends, the program must not run on without
/// it. Then it is ended as when `patience` is over.
pub fn ask_while(
    command: &mut Command,
    patience: Duration,
    most: usize,
    goes_on: &dyn Fn() -> bool,
) -> Result<Answer, Unanswered> {
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        // A group of its own, so that its children end with it.
        .process_group(0);
    let mut child = started(command)?;
    let (said, aside) = (
        keep(child.stdout.take(), most),
        keep(child.stderr.take(), most),
    );
    let ended = ended(&mut child, patience, goes_on);
    // The group first, for its children. Then the program by itself: it may have left the group.
    let _ = kill_process_group(Pid::from_child(&child), Signal::KILL);
    end(&mut child);
    let ended = ended.ok_or(Unanswered::Silent)?;
    // Not for ever: a child that left the group may still hold an output.
    let until = Instant::now() + GRACE;
    let text = |(kept, read): Kept| {
        let _ = read.recv_timeout(until.saturating_duration_since(Instant::now()));
        let kept = kept.lock();
        kept.map(|kept| (String::from_utf8_lossy(&kept.0).into_owned(), kept.1))
            .unwrap_or_default()
    };
    let ((said, cut), (aside, aside_cut)) = (text(said), text(aside));
    Ok(Answer {
        said,
        aside,
        well: ended.success(),
        code: ended.code(),
        cut,
        aside_cut,
    })
}

/// Has the program do something, and gives how it ended: nothing that it prints is wanted. As with [`ask`], it
/// gets no input, and is ended when `patience` is over. But it stays in the group of whoever starts it. So it
/// ends with an extension that bark ends, and what it started goes the same way: here only the program is ended.
pub fn tell(command: &mut Command, patience: Duration) -> Result<ExitStatus, Unanswered> {
    let nothing = Stdio::null;
    let command = command.stdin(nothing()).stdout(nothing()).stderr(nothing());
    let mut child = started(command)?;
    let ended = ended(&mut child, patience, &|| true);
    end(&mut child);
    ended.ok_or(Unanswered::Silent)
}

fn started(command: &mut Command) -> Result<Child, Unanswered> {
    command.spawn().map_err(|error| match error.kind() {
        ErrorKind::NotFound => Unanswered::Missing,
        _ => Unanswered::Unstarted,
    })
}

/// How it ended by itself, if it did before `patience` was over and while `goes_on` said so.
fn ended(child: &mut Child, patience: Duration, goes_on: &dyn Fn() -> bool) -> Option<ExitStatus> {
    let until = Instant::now() + patience;
    loop {
        match child.try_wait() {
            Ok(None) if Instant::now() < until && goes_on() => std::thread::sleep(INTERVAL),
            Ok(ended) => return ended,
            Err(_) => return None,
        }
    }
}

/// Not for ever either: a program that runs as somebody else is not ended by this, and is left then.
fn end(child: &mut Child) {
    let _ = child.kill();
    let until = Instant::now() + GRACE;
    while matches!(child.try_wait(), Ok(None)) && Instant::now() < until {
        std::thread::sleep(INTERVAL);
    }
}

/// What was read so far and whether there was more than is kept, and the news that there is no more.
type Kept = (Arc<Mutex<(Vec<u8>, bool)>>, Receiver<()>);

/// Reads an output to its end, also when enough is kept: a program that cannot write does not end.
fn keep(output: Option<impl Read + Send + 'static>, most: usize) -> Kept {
    let kept = Arc::new(Mutex::new((Vec::new(), false)));
    let (done, read) = channel();
    let keeps = Arc::clone(&kept);
    std::thread::spawn(move || {
        let mut part = [0; 4096];
        let mut output = output;
        while let Some(Ok(length @ 1..)) = output.as_mut().map(|output| output.read(&mut part)) {
            if let Ok(mut kept) = keeps.lock() {
                let room = most.saturating_sub(kept.0.len());
                kept.0.extend_from_slice(&part[..length.min(room)]);
                kept.1 |= length > room;
            }
        }
        let _ = done.send(());
    });
    (kept, read)
}
