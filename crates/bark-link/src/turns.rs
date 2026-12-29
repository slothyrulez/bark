use std::time::{Duration, Instant};

use crate::{LinkError, LinkKey};

/// After the first dial that fails, or transfer that breaks. Each further one doubles it.
const FIRST_WAIT: Duration = Duration::from_secs(1);
const LONGEST_WAIT: Duration = Duration::from_secs(60);
/// The other machine sends this one away, and this one does not see why. Each further time doubles it.
const BUSY_WAIT: Duration = Duration::from_secs(2);
/// How long a machine that was sent away has to come once it is its turn.
const TURN: Duration = Duration::from_secs(10);

/// Which of two machines fetches files from the other, and when: one at a time, whichever way. It knows
/// neither the network nor a clock: it is told what happens, and when. It says when this machine may
/// dial, not whether there is anything to fetch.
///
/// Who dials fetches. So nobody would hear of one that only gives: it dials once while the other
/// fetches, is sent away, and comes next.
#[derive(Debug)]
pub struct Turns {
    has_smaller_key: bool,
    runs: Option<Fetches>,
    is_dialling: bool,
    /// The other machine's dial was let in while this one dialled.
    has_crossed: bool,
    knock: Knock,
    /// Files of the other machine were on their way while this one dialled.
    has_met: bool,
    /// The other machine was sent away and has not come since.
    owes_turn: bool,
    /// Until then the turn is the other machine's.
    theirs_until: Option<Instant>,
    dial_at: Instant,
    /// Dials that failed and transfers that broke, since the last one that arrived whole.
    failures: u32,
    /// How often in a row it was sent away without a reason that it sees.
    sent_away: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Fetches {
    This,
    Other,
}

/// The one dial of this machine while the other fetches.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Knock {
    TooSoon,
    Due,
    Heard,
}

impl Turns {
    /// Between machine `own`, which is this one, and `peer`.
    pub fn new(own: LinkKey, peer: LinkKey, now: Instant) -> Self {
        Self::fresh(own.as_bytes() < peer.as_bytes(), now)
    }

    fn fresh(has_smaller_key: bool, now: Instant) -> Self {
        Self {
            has_smaller_key,
            runs: None,
            is_dialling: false,
            has_crossed: false,
            knock: Knock::TooSoon,
            has_met: false,
            owes_turn: false,
            theirs_until: None,
            dial_at: now,
            failures: 0,
            sent_away: 0,
        }
    }

    /// When this machine may dial to fetch. `None` while something else has to happen first.
    pub fn dial_at(&self) -> Option<Instant> {
        let may_dial = match self.runs {
            None => true,
            Some(Fetches::Other) => self.knock == Knock::Due,
            Some(Fetches::This) => false,
        };
        let at = self
            .theirs_until
            .map_or(self.dial_at, |it| it.max(self.dial_at));
        (may_dial && !self.is_dialling).then_some(at)
    }

    /// It dials now. `dialled`, `failed` or `gives_up` ends that.
    pub fn dials(&mut self) {
        self.is_dialling = true;
        self.has_crossed = false;
        self.has_met = self.runs.is_some();
    }

    /// The other machine has let this one in. Whether this one fetches now, in place of any transfer
    /// that ran: the other one says with it that this is over.
    pub fn dialled(&mut self) -> bool {
        self.is_dialling = false;
        if !self.has_crossed {
            self.begin(Fetches::This);
        }
        !self.has_crossed
    }

    /// The dial led to nothing. `chance` is from 0 to 1.
    pub fn failed(&mut self, now: Instant, why: &LinkError, chance: f64) {
        self.is_dialling = false;
        if *why == LinkError::Busy && self.has_met {
            // The other one knows now, so nothing but the end of the transfer is to wait for. It may
            // even be over already.
            self.knock = Knock::Heard;
            self.dial_at = now;
        } else {
            self.wait(now, why, chance);
        }
        self.gives_up(now);
    }

    /// Nobody waits for this dial any more. That says nothing about the line, so it is no failure.
    pub fn gives_up(&mut self, now: Instant) {
        self.is_dialling = false;
        if self.runs.is_none() {
            self.leave_turn(now);
        }
    }

    /// The other machine dialled. Whether it fetches now. If not, it is closed with `Busy`.
    pub fn arrives(&mut self) -> bool {
        // It fetches one at a time, so one that dials again has lost the old connection.
        let is_free = self.runs != Some(Fetches::This);
        let gives_way = !self.is_dialling || !self.has_smaller_key;
        let may_fetch = is_free && gives_way;
        self.owes_turn = !may_fetch;
        if may_fetch {
            self.has_crossed = self.is_dialling;
            self.has_met = true;
            self.theirs_until = None;
            self.begin(Fetches::Other);
        }
        may_fetch
    }

    /// The other machine asks for something over the connection that was let in. So it is not waiting
    /// for an answer any more, and a dial of this one crosses nothing.
    pub fn asked(&mut self) {
        if self.knock == Knock::TooSoon {
            self.knock = Knock::Due;
        }
    }

    /// The transfer that ran is over. `why` if it broke.
    pub fn ended(&mut self, now: Instant, why: Option<&LinkError>, chance: f64) {
        match (self.runs.take(), why) {
            (Some(Fetches::This), Some(why)) => self.wait(now, why, chance),
            (Some(Fetches::This), None) => {
                self.failures = 0;
                self.dial_at = now;
            }
            _ => self.dial_at = now,
        }
        self.leave_turn(now);
    }

    /// Whatever it knew is old, for example because this machine slept. That goes for a dial that is
    /// under way too, so nothing may be said about that one any more.
    pub fn start_over(&mut self, now: Instant) {
        *self = Self::fresh(self.has_smaller_key, now);
    }

    fn begin(&mut self, fetches: Fetches) {
        self.runs = Some(fetches);
        self.knock = Knock::TooSoon;
        self.sent_away = 0;
    }

    fn leave_turn(&mut self, now: Instant) {
        if self.owes_turn {
            self.owes_turn = false;
            self.theirs_until = Some(now + TURN);
        }
    }

    fn wait(&mut self, now: Instant, why: &LinkError, chance: f64) {
        let by_chance = |wait: Duration| wait.min(LONGEST_WAIT).mul_f64(0.5 + chance / 2.0);
        self.dial_at = now
            + match why {
                LinkError::Busy => {
                    let wait = BUSY_WAIT * 2_u32.pow(self.sent_away.min(5));
                    self.sent_away = self.sent_away.saturating_add(1);
                    by_chance(wait)
                }
                // It would say the same again.
                LinkError::OtherProtocol | LinkError::OtherMachine | LinkError::Refused => {
                    LONGEST_WAIT
                }
                _ => {
                    let wait = FIRST_WAIT * 2_u32.pow(self.failures.min(6));
                    self.failures = self.failures.saturating_add(1);
                    by_chance(wait)
                }
            };
    }
}
