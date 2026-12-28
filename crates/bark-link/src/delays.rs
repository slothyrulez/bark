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
    /// Since when the next piece takes a while.
    since: Option<Instant>,
}

impl Delays {
    /// `start` is when the transfer began.
    pub fn new(start: Instant) -> Self {
        Self {
            start,
            said: 0,
            since: None,
        }
    }

    /// The other machine asks for more time. It counts from the start of the transfer, because what it
    /// said over some time may arrive, or be read, at once.
    pub fn asks(&mut self, now: Instant) -> Result<(), LinkError> {
        self.said = self.said.saturating_add(1);
        if now.saturating_duration_since(self.start) < EACH * (self.said - 1) {
            return Err(LinkError::OtherProtocol);
        }
        let since = *self.since.get_or_insert(now);
        if now.saturating_duration_since(since) >= LONGEST {
            return Err(LinkError::Silent);
        }
        Ok(())
    }

    /// The piece is there.
    pub fn end(&mut self) {
        self.since = None;
    }
}
