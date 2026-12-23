use std::time::{Duration, Instant};

use crate::link::PATIENCE;
use crate::{LinkError, LinkKey};

/// After the first dial that fails. Each further one doubles it.
const FIRST_WAIT: Duration = Duration::from_secs(1);
const LONGEST_WAIT: Duration = Duration::from_secs(60);

/// When to dial a machine, and which of two connections with it stays. It knows neither the network nor
/// a clock: it is told what happens, and when.
///
/// A machine dials only while it has no connection. So one that dials has lost the old connection, also
/// if this side has not noticed yet, and the newer one stays. Only two dials that cross are different:
/// the first that is let in stays, and if both were, the one of the machine with the smaller key.
#[derive(Debug)]
pub struct Upkeep {
    has_smaller_key: bool,
    kept: Option<Kept>,
    is_dialling: bool,
    dial_at: Instant,
    /// Dials that failed, and connections that did not last.
    failures: u32,
}

#[derive(Debug)]
struct Kept {
    is_ours: bool,
    since: Instant,
}

impl Upkeep {
    /// What machine `own` does about its connection to `peer`.
    pub fn new(own: LinkKey, peer: LinkKey, now: Instant) -> Self {
        Self::fresh(own.as_bytes() < peer.as_bytes(), now)
    }

    fn fresh(has_smaller_key: bool, now: Instant) -> Self {
        Self {
            has_smaller_key,
            kept: None,
            is_dialling: false,
            dial_at: now,
            failures: 0,
        }
    }

    /// When to dial. `None` while it dials or is connected.
    pub fn dial_at(&self) -> Option<Instant> {
        (self.kept.is_none() && !self.is_dialling).then_some(self.dial_at)
    }

    /// It dials now. `dialled` or `failed` ends that.
    pub fn dials(&mut self) {
        self.is_dialling = true;
    }

    /// The other machine has let this one in. Whether that connection stays, in place of any other.
    pub fn dialled(&mut self, now: Instant) -> bool {
        self.is_dialling = false;
        // There was none when it began to dial, so one that is there now has crossed it.
        let stays = self.has_smaller_key || self.kept.is_none();
        if stays {
            self.keep(true, now);
        }
        stays
    }

    /// `chance` is from 0 to 1.
    pub fn failed(&mut self, now: Instant, why: &LinkError, chance: f64) {
        self.is_dialling = false;
        self.wait(now, why, chance);
    }

    /// The other machine dialled. Whether that connection stays, in place of any other.
    pub fn arrives(&mut self, now: Instant) -> bool {
        // No dial takes longer than `PATIENCE`, so one that comes later has crossed nothing.
        let may_cross =
            |kept: &Kept| kept.is_ours && now.saturating_duration_since(kept.since) < PATIENCE;
        let stays = !self.kept.as_ref().is_some_and(may_cross);
        if stays {
            self.keep(false, now);
        }
        stays
    }

    /// The connection that stayed has ended.
    pub fn ended(&mut self, now: Instant, why: &LinkError, chance: f64) {
        let Some(kept) = self.kept.take() else { return };
        if now.saturating_duration_since(kept.since) >= PATIENCE {
            self.failures = 0;
        }
        self.wait(now, why, chance);
    }

    /// There is a reason to try now, for example a new message.
    pub fn nudge(&mut self, now: Instant) {
        self.dial_at = now;
    }

    /// Whatever it knew is old, for example because this machine slept. That goes for a dial that is
    /// under way too, so nothing may be said about that one any more.
    pub fn start_over(&mut self, now: Instant) {
        *self = Self::fresh(self.has_smaller_key, now);
    }

    fn keep(&mut self, is_ours: bool, since: Instant) {
        self.kept = Some(Kept { is_ours, since });
    }

    fn wait(&mut self, now: Instant, why: &LinkError, chance: f64) {
        self.dial_at = now
            + match why {
                // The newer connection is on its way. If not, the other side lets this one in by then.
                LinkError::Replaced => PATIENCE,
                // It would say the same again. Once it has changed, it dials by itself.
                LinkError::OtherProtocol | LinkError::OtherMachine | LinkError::Refused => {
                    LONGEST_WAIT
                }
                _ => {
                    let wait = FIRST_WAIT * 2_u32.pow(self.failures.min(6));
                    self.failures = self.failures.saturating_add(1);
                    wait.min(LONGEST_WAIT).mul_f64(0.5 + chance / 2.0)
                }
            };
    }
}
