use std::time::{Duration, Instant};

use crate::LinkError;

/// Honest ones say it every five seconds.
const EACH: Duration = Duration::from_secs(1);
/// Longer than it takes to read the largest file from a slow disk.
const LONGEST: Duration = Duration::from_secs(600);

/// How often and how long a machine that gives files may say that the next piece takes a while. It costs
/// this side more to read than the other one to say. It knows no clock: it is told when things happen.
#[derive(Debug)]
pub struct Delays {
    start: Instant,
    said: u32,
}

/// The wait for one piece.
#[derive(Debug)]
pub struct Delay<'a> {
    all: &'a mut Delays,
    /// When the other machine first said that this piece takes a while.
    since: Option<Instant>,
}

impl Delays {
    /// `start` is when the transfer began.
    pub fn new(start: Instant) -> Self {
        Self { start, said: 0 }
    }

    /// This side waits for the next piece now.
    pub fn wait(&mut self) -> Delay<'_> {
        Delay {
            all: self,
            since: None,
        }
    }
}

impl Delay<'_> {
    /// The other machine asks for more time. How often is counted from the start of the transfer, because
    /// what it said over some time may arrive, or be read, at once.
    pub fn asks(&mut self, now: Instant) -> Result<(), LinkError> {
        self.all.said = self.all.said.saturating_add(1);
        if now.saturating_duration_since(self.all.start) < EACH * (self.all.said - 1) {
            return Err(LinkError::OtherProtocol);
        }
        let since = *self.since.get_or_insert(now);
        if now.saturating_duration_since(since) >= LONGEST {
            return Err(LinkError::Silent);
        }
        Ok(())
    }
}
