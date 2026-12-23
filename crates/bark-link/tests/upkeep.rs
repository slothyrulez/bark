//! When a machine dials, and which of two connections stays. Without network, and with the time made up.

use std::time::{Duration, Instant};

use bark_link::{LinkError, LinkKey, LinkSecret, Upkeep};

const SECOND: Duration = Duration::from_secs(1);
const LONGEST: Duration = Duration::from_secs(60);
/// The most that a dial may take.
const DIAL: Duration = Duration::from_secs(10);

/// The smaller one first.
fn keys() -> [LinkKey; 2] {
    let mut keys = [1, 2].map(|secret| LinkSecret::from_bytes(&[secret; 32]).key());
    keys.sort_by_key(|key| *key.as_bytes());
    keys
}

/// One of the two machines. The clock stands still unless `later` is called.
struct Side {
    upkeep: Upkeep,
    now: Instant,
}

impl Side {
    fn new(has_smaller_key: bool) -> Self {
        let now = Instant::now();
        let [small, large] = keys();
        let (own, peer) = if has_smaller_key {
            (small, large)
        } else {
            (large, small)
        };
        let upkeep = Upkeep::new(own, peer, now);
        Self { upkeep, now }
    }

    fn later(&mut self, time: Duration) {
        self.now += time;
    }

    fn dial(&mut self) {
        assert!(self.wait().is_some(), "it may dial");
        self.upkeep.dials();
        assert_eq!(self.wait(), None, "one dial at a time");
    }

    /// Dials, and is connected.
    fn dialled(&mut self) {
        self.dial();
        assert!(self.upkeep.dialled(self.now));
    }

    fn fail(&mut self, why: &LinkError) -> Duration {
        self.dial();
        self.upkeep.failed(self.now, why, 1.0);
        self.wait().unwrap()
    }

    fn end(&mut self, why: &LinkError) -> Duration {
        self.upkeep.ended(self.now, why, 1.0);
        self.wait().unwrap()
    }

    fn arrives(&mut self) -> bool {
        self.upkeep.arrives(self.now)
    }

    /// How long until it dials. `None` if it does not want to.
    fn wait(&self) -> Option<Duration> {
        let at = self.upkeep.dial_at()?;
        Some(at.saturating_duration_since(self.now))
    }
}

/// The other one dials only if it has no connection. So the old one is dead, although this side has not
/// noticed yet, and also if this side dialled it and has the smaller key.
#[test]
fn a_machine_that_restarted_gets_in_while_the_old_connection_still_looks_alive() {
    for is_smaller in [true, false] {
        let mut side = Side::new(is_smaller);
        side.dialled();
        side.later(DIAL);
        assert!(side.arrives(), "{is_smaller}");
        // And again, however soon after it: the other side made both.
        assert!(side.arrives(), "{is_smaller}");
        assert_eq!(side.wait(), None, "{is_smaller}");
    }
}

/// Both dialled before they heard of each other. Without this, each could close what the other keeps.
#[test]
fn of_two_that_cross_the_first_that_was_let_in_stays() {
    for is_smaller in [true, false] {
        let (mut first, mut second) = (Side::new(is_smaller), Side::new(!is_smaller));
        first.dial();
        second.dial();
        assert!(second.arrives());
        assert!(first.upkeep.dialled(first.now));
        first.later(DIAL - Duration::from_millis(1));
        assert!(!first.arrives());
        second.upkeep.failed(second.now, &LinkError::Replaced, 1.0);
        assert_eq!((first.wait(), second.wait()), (None, None));
    }
}

/// Each side has let the other one in before its own dial has ended.
#[test]
fn when_both_dials_succeed_the_same_one_stays() {
    let (mut small, mut large) = (Side::new(true), Side::new(false));
    small.dial();
    large.dial();
    assert!(small.arrives() && large.arrives());
    assert!(small.upkeep.dialled(small.now), "its own");
    assert!(!large.upkeep.dialled(large.now), "not its own");
    // The one that lost ends a little later, and nobody dials because of it.
    assert_eq!((small.wait(), large.wait()), (None, None));
}

/// The larger key gives up its own only for one that is there.
#[test]
fn a_connection_that_came_and_went_while_it_dialled_changes_nothing() {
    let mut large = Side::new(false);
    large.dial();
    assert!(large.arrives());
    large.upkeep.ended(large.now, &LinkError::Lost, 1.0);
    assert_eq!(large.wait(), None, "it dials already");
    assert!(large.upkeep.dialled(large.now));
}

#[test]
fn it_waits_longer_after_each_dial_that_fails() {
    let mut side = Side::new(true);
    assert_eq!(side.wait(), Some(Duration::ZERO), "at once at first");
    for seconds in [1, 2, 4, 8, 16, 32, 60, 60] {
        assert_eq!(side.fail(&LinkError::Silent), seconds * SECOND);
    }
    for _ in 0..100 {
        assert_eq!(side.fail(&LinkError::Silent), LONGEST);
    }
}

/// So that two machines do not dial at the same moment for ever.
#[test]
fn chance_takes_up_to_half_of_the_time_away() {
    for (chance, wait) in [(0.0, 500), (0.5, 750), (1.0, 1000)] {
        let mut side = Side::new(true);
        side.dial();
        side.upkeep.failed(side.now, &LinkError::Silent, chance);
        assert_eq!(side.wait(), Some(Duration::from_millis(wait)));
    }
}

#[test]
fn only_a_connection_that_lasted_makes_the_wait_short_again() {
    let mut side = Side::new(true);
    for _ in 0..3 {
        side.fail(&LinkError::Silent);
    }
    side.dialled();
    side.later(DIAL - Duration::from_millis(1));
    assert_eq!(side.end(&LinkError::Lost), 8 * SECOND, "too short");
    assert!(side.arrives());
    side.later(DIAL);
    assert_eq!(side.end(&LinkError::Lost), SECOND);
}

/// Asking again soon would not help. When the other machine changes, it dials.
#[test]
fn it_asks_rarely_when_the_other_side_cannot_or_will_not_talk() {
    for why in [
        LinkError::OtherProtocol,
        LinkError::OtherMachine,
        LinkError::Refused,
    ] {
        let mut side = Side::new(true);
        assert_eq!(side.fail(&why), LONGEST, "{why}");
        side.dialled();
        assert_eq!(side.end(&why), LONGEST, "{why}");
    }
}

/// Else the two could close each other's connection for ever.
#[test]
fn after_it_was_replaced_it_waits_for_the_newer_one() {
    let mut side = Side::new(false);
    assert_eq!(side.fail(&LinkError::Replaced), DIAL);
    side.dialled();
    assert_eq!(side.end(&LinkError::Replaced), DIAL);
    assert!(side.arrives());
    assert_eq!(side.wait(), None);
}

/// A machine that restarted just after they connected is taken for one that crossed. It gets in with
/// its next dial.
#[test]
fn one_that_was_refused_by_mistake_gets_in_the_next_time() {
    let (mut small, mut large) = (Side::new(true), Side::new(false));
    small.dialled();
    assert!(!small.arrives());
    let wait = large.fail(&LinkError::Replaced);
    small.later(wait);
    assert!(small.arrives());
}

#[test]
fn a_nudge_makes_it_dial_at_once() {
    let mut side = Side::new(true);
    side.fail(&LinkError::Silent);
    side.fail(&LinkError::Silent);
    side.upkeep.nudge(side.now);
    assert_eq!(side.wait(), Some(Duration::ZERO));
    assert_eq!(
        side.fail(&LinkError::Silent),
        4 * SECOND,
        "many of them do not make it dial more often after that"
    );
    // Neither while it dials nor while it is connected.
    side.dial();
    side.upkeep.nudge(side.now);
    assert_eq!(side.wait(), None);
    assert!(side.upkeep.dialled(side.now));
    side.upkeep.nudge(side.now);
    assert_eq!(side.wait(), None);
}

/// After this machine slept.
#[test]
fn when_it_starts_over_it_forgets_everything() {
    let mut side = Side::new(true);
    for _ in 0..5 {
        side.fail(&LinkError::Silent);
    }
    side.dialled();
    side.upkeep.start_over(side.now);
    assert_eq!(side.wait(), Some(Duration::ZERO));
    assert_eq!(side.fail(&LinkError::Silent), SECOND);
    // Also a dial that is under way: it may be from before, or go to an old address.
    side.dial();
    side.upkeep.start_over(side.now);
    assert_eq!(side.wait(), Some(Duration::ZERO));
}
