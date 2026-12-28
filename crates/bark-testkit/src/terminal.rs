//! A terminal for a program under test. Some programs ask only where somebody sits: what they show there is read
//! here, and what somebody would type is written.

use std::fs::File;
use std::io::{Read as _, Write as _};
use std::os::fd::{AsFd as _, BorrowedFd};
use std::process::{Command, ExitStatus, Stdio};
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use rustix::fs::{Mode, OFlags, open};
use rustix::io::{FdFlags, fcntl_setfd};
use rustix::pty::{OpenptFlags, grantpt, openpt, ptsname, unlockpt};

use crate::process::{LIMIT, ended, read};
use crate::wait::INTERVAL;

/// Both sides of a terminal: the one that the test reads and types at, and the one that a program gets.
pub struct Terminal {
    ours: File,
    theirs: File,
}

/// What a program did at a [`Terminal`].
#[derive(Debug)]
pub struct Seen {
    pub status: ExitStatus,
    /// All that the terminal showed, in the order in which it came: what the program wrote to the outputs that
    /// were the terminal, and what was typed, which a terminal shows too. Line ends are `\n`.
    pub terminal: String,
    /// What it wrote to an output that the test gave it as a pipe.
    pub stdout: String,
    pub stderr: String,
}

impl Default for Terminal {
    fn default() -> Self {
        Self::new()
    }
}

impl Terminal {
    #[track_caller]
    pub fn new() -> Self {
        let ours = openpt(OpenptFlags::RDWR | OpenptFlags::NOCTTY).unwrap();
        // The program must not hold this side open: the test would wait for its end for ever.
        fcntl_setfd(&ours, FdFlags::CLOEXEC).unwrap();
        grantpt(&ours).unwrap();
        unlockpt(&ours).unwrap();
        let name = ptsname(&ours, Vec::new()).unwrap();
        let flags = OFlags::RDWR | OFlags::NOCTTY | OFlags::CLOEXEC;
        let theirs = open(name.as_c_str(), flags, Mode::empty()).unwrap();
        Self {
            ours: ours.into(),
            theirs: theirs.into(),
        }
    }

    /// The program's side, for its input or for one of its outputs.
    #[track_caller]
    pub fn end(&self) -> Stdio {
        self.theirs.try_clone().unwrap().into()
    }

    /// The program's side for the test itself, where the test stands for the program. The terminal is one as long
    /// as this [`Terminal`] is there.
    pub fn theirs(&self) -> BorrowedFd<'_> {
        self.theirs.as_fd()
    }

    /// The program's side for all three, as when somebody starts it by hand.
    #[track_caller]
    pub fn gives(&self, command: &mut Command) {
        command
            .stdin(self.end())
            .stdout(self.end())
            .stderr(self.end());
    }

    /// Runs the program to its end. Each of `typed` is a text that the terminal must show first, and what is typed
    /// then: so an answer comes after its question, as from somebody who reads.
    #[track_caller]
    pub fn run(self, command: &mut Command, typed: &[(&str, &str)]) -> Seen {
        let mut child = command.spawn().unwrap();
        // The command holds the ends that it was given, and would keep the program's side open.
        command
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let (stdout, stderr) = (read(child.stdout.take()), read(child.stderr.take()));
        let shown = Arc::new(Mutex::new(Vec::new()));
        let (mut reads, keeps) = (self.ours.try_clone().unwrap(), Arc::clone(&shown));
        let (sender, all_read) = channel::<()>();
        std::thread::spawn(move || {
            let _ends_with_this = sender;
            let mut part = [0; 4096];
            // Where the other side is closed, a read fails or gives nothing, by the system.
            while let Ok(length @ 1..) = reads.read(&mut part) {
                let part = part[..length].iter().filter(|byte| **byte != b'\r');
                keeps.lock().unwrap().extend(part);
            }
        });
        let text = || String::from_utf8_lossy(&shown.lock().unwrap()).into_owned();
        let settle = || {
            let length = || shown.lock().unwrap().len();
            let mut before = length();
            loop {
                std::thread::sleep(INTERVAL * 3);
                let now = length();
                if now == before {
                    break;
                }
                before = now;
            }
        };
        let mut ours = self.ours;
        let until = Instant::now() + LIMIT;
        let mut from = 0;
        for (after, line) in typed {
            loop {
                let found = {
                    let shown = shown.lock().unwrap();
                    let rest = &shown[from..];
                    let after = after.as_bytes();
                    rest.windows(after.len()).position(|it| it == after)
                };
                if let Some(at) = found {
                    from += at + after.len();
                    break;
                }
                if child.try_wait().unwrap().is_some() || Instant::now() >= until {
                    settle();
                    panic!("the terminal did not show {after:?}, but: {}", text());
                }
                std::thread::sleep(INTERVAL);
            }
            ours.write_all(line.as_bytes()).unwrap();
        }
        let status = ended(&mut child);
        // What it wrote last is read before its side is closed: some systems drop what nobody has read then.
        settle();
        drop(self.theirs);
        // Then the reader comes to the end, and has all of it.
        let ended = all_read.recv_timeout(LIMIT);
        assert_eq!(
            ended,
            Err(RecvTimeoutError::Disconnected),
            "the program ended, but something else holds the terminal open"
        );
        let all = |from: Receiver<Vec<u8>>| {
            let read = from
                .recv_timeout(LIMIT)
                .expect("something holds its output open");
            String::from_utf8_lossy(&read).into_owned()
        };
        Seen {
            status,
            terminal: text(),
            stdout: all(stdout),
            stderr: all(stderr),
        }
    }
}
