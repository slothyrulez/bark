use std::time::{Duration, Instant};

/// How long nothing may move. Long, because the other machine may read from a slow disk, and because it gives
/// room back only in large steps, an eighth of `FILES_ROOM`.
const STILL: Duration = Duration::from_secs(60);

/// How long to wait for a machine that is slow. It knows no clock: it is told when things happen, and how
/// often something has moved until then.
#[derive(Debug)]
pub struct Patience {
    moved: u64,
    until: Instant,
    end: Option<Instant>,
}

impl Patience {
    /// As long as something moves in every minute.
    pub fn new(now: Instant, moved: u64) -> Self {
        Self {
            moved,
            until: now + STILL,
            end: None,
        }
    }

    /// Not longer than this either, for what nobody else has a clock for.
    pub fn at_most(self, longest: Duration) -> Self {
        let end = self.until - STILL + longest;
        Self {
            until: self.until.min(end),
            end: Some(end),
            ..self
        }
    }

    /// When to ask `goes_on`.
    pub fn until(&self) -> Instant {
        self.until
    }

    /// Whether to wait until a new `until`.
    pub fn goes_on(&mut self, now: Instant, moved: u64) -> bool {
        let is_over = moved == self.moved || self.end.is_some_and(|end| now >= end);
        self.moved = moved;
        let until = now + STILL;
        self.until = self.end.map_or(until, |end| end.min(until));
        !is_over
    }
}
