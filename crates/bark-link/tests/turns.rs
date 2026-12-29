//! Which of two machines fetches files from the other, and when. Without network, and with the time made
//! up.

use std::time::{Duration, Instant};

use bark_link::{LinkError, LinkKey, LinkSecret, Turns};

const SECOND: Duration = Duration::from_secs(1);
const LONGEST: Duration = Duration::from_secs(60);
/// How long the other machine has to come once it is its turn.
const TURN: Duration = Duration::from_secs(10);

/// One of the two machines. The clock stands still unless `later` is called.
struct Side {
    turns: Turns,
    now: Instant,
}

impl Side {
    fn new(has_smaller_key: bool) -> Self {
        let now = Instant::now();
        let mut keys = [1, 2].map(|secret| LinkSecret::from_bytes(&[secret; 32]).key());
        keys.sort_by_key(|key: &LinkKey| *key.as_bytes());
        let [small, large] = keys;
        let (own, peer) = if has_smaller_key {
            (small, large)
        } else {
            (large, small)
        };
        let turns = Turns::new(own, peer, now);
        Self { turns, now }
    }

    fn both() -> [Self; 2] {
        [true, false].map(Self::new)
    }

    fn later(&mut self, time: Duration) {
        self.now += time;
    }

    /// How long until it may dial. `None` if something else has to happen first.
    fn wait(&self) -> Option<Duration> {
        let at = self.turns.dial_at()?;
        Some(at.saturating_duration_since(self.now))
    }

    fn dial(&mut self) {
        assert_eq!(self.wait(), Some(Duration::ZERO), "it may dial");
        self.turns.dials();
        assert_eq!(self.wait(), None, "one dial at a time");
    }

    /// Dials, and fetches.
    fn fetch(&mut self) {
        self.dial();
        assert!(self.turns.dialled());
        assert_eq!(self.wait(), None, "one transfer at a time");
    }

    fn fail(&mut self, why: &LinkError, chance: f64) -> Option<Duration> {
        self.dial();
        self.turns.failed(self.now, why, chance);
        self.wait()
    }

    fn arrives(&mut self) -> bool {
        self.turns.arrives()
    }

    /// The other one dials, is let in and asks.
    fn give(&mut self) {
        assert!(self.arrives());
        self.turns.asked();
    }

    fn end(&mut self, why: Option<&LinkError>) -> Option<Duration> {
        self.turns.ended(self.now, why, 1.0);
        self.wait()
    }
}

#[test]
fn one_that_fetched_all_may_fetch_the_next_at_once() {
    for mut side in Side::both() {
        side.fetch();
        assert_eq!(side.end(None), Some(Duration::ZERO));
        side.fetch();
    }
}

#[test]
fn who_dials_while_this_side_fetches_is_sent_away_and_comes_next() {
    for mut side in Side::both() {
        side.fetch();
        assert!(!side.arrives());
        side.later(LONGEST);
        assert_eq!(
            side.end(None),
            Some(TURN),
            "from the end, not from the dial"
        );
        side.later(SECOND);
        assert!(side.arrives());
        assert_eq!(side.end(None), Some(Duration::ZERO), "that was its turn");
    }
}

#[test]
fn who_does_not_come_loses_the_turn() {
    for mut side in Side::both() {
        side.fetch();
        assert!(!side.arrives());
        side.end(None);
        side.later(TURN);
        side.fetch();
        assert_eq!(side.end(None), Some(Duration::ZERO), "only once");
    }
}

/// Else the other one would never hear that somebody waits.
#[test]
fn one_that_gives_knocks_once_and_waits_for_the_end() {
    for mut side in Side::both() {
        side.give();
        assert_eq!(side.fail(&LinkError::Busy, 1.0), None);
        side.later(LONGEST);
        side.turns.asked();
        assert_eq!(side.wait(), None, "also when the other asks again");
        assert_eq!(side.end(None), Some(Duration::ZERO));
        side.fetch();
        side.end(None);
        side.give();
        assert_eq!(side.wait(), Some(Duration::ZERO), "once for each transfer");
    }
}

/// The other side has let it in, so what it fetched is over there.
#[test]
fn a_knock_that_is_let_in_is_a_transfer() {
    for mut side in Side::both() {
        side.give();
        side.fetch();
        assert!(!side.arrives());
    }
}

/// Until then the other one may still wait for the answer to its dial. A knock would cross that, and
/// take the turn away again.
#[test]
fn one_that_gives_knocks_only_when_the_other_has_asked() {
    for mut side in Side::both() {
        assert!(side.arrives());
        side.later(LONGEST);
        assert_eq!(side.wait(), None);
        side.turns.asked();
        assert_eq!(side.wait(), Some(Duration::ZERO));
    }
}

/// It fetches one at a time, so it has lost the old connection, also if this side has not noticed.
#[test]
fn a_new_dial_of_the_one_that_fetches_takes_the_place_of_the_old() {
    for mut side in Side::both() {
        side.give();
        assert!(side.arrives());
        assert_eq!(side.wait(), None, "it has not asked over this one");
        side.turns.asked();
        assert_eq!(side.fail(&LinkError::Busy, 1.0), None);
        side.give();
        assert_eq!(side.wait(), Some(Duration::ZERO), "nobody knocked at it");
    }
}

#[test]
fn of_two_dials_that_cross_the_one_of_the_smaller_key_stays() {
    let [mut small, mut large] = Side::both();
    small.dial();
    large.dial();
    assert!(!small.arrives());
    assert!(large.arrives());
    large.turns.failed(large.now, &LinkError::Busy, 1.0);
    assert!(small.turns.dialled());
    assert_eq!(large.wait(), None, "it has knocked already");
    assert_eq!(small.end(None), Some(TURN), "the other comes next");
    assert_eq!(large.end(None), Some(Duration::ZERO));
}

#[test]
fn if_both_that_crossed_are_let_in_the_larger_key_gives_way() {
    let mut large = Side::new(false);
    large.dial();
    assert!(large.arrives());
    assert!(!large.turns.dialled());
    large.end(None);
    large.fetch();
}

/// The other one is owed a turn, also if the dial that sent it away led to nothing.
#[test]
fn a_crossed_dial_that_fails_leaves_the_turn_to_the_other() {
    let mut small = Side::new(true);
    small.dial();
    assert!(!small.arrives());
    small.turns.failed(small.now, &LinkError::Silent, 1.0);
    assert_eq!(small.wait(), Some(TURN));
}

#[test]
fn a_dial_that_is_given_up_makes_nobody_wait() {
    for mut side in Side::both() {
        side.dial();
        side.turns.gives_up(side.now);
        assert_eq!(side.wait(), Some(Duration::ZERO));
        assert_eq!(side.fail(&LinkError::Lost, 1.0), Some(SECOND), "no failure");
    }
    let mut small = Side::new(true);
    small.dial();
    assert!(!small.arrives());
    small.turns.gives_up(small.now);
    assert_eq!(small.wait(), Some(TURN), "the turn is still owed");
}

/// The transfer that sent it away is over before it hears of it. It is its turn now.
#[test]
fn an_answer_that_comes_after_the_end_makes_nobody_wait() {
    for mut side in Side::both() {
        side.give();
        side.dial();
        side.end(None);
        side.turns.failed(side.now, &LinkError::Busy, 1.0);
        assert_eq!(side.wait(), Some(Duration::ZERO));
        assert_eq!(
            side.fail(&LinkError::Busy, 1.0),
            Some(2 * SECOND),
            "only once"
        );
    }
    let mut large = Side::new(false);
    large.dial();
    assert!(large.arrives());
    large.end(None);
    large.turns.failed(large.now, &LinkError::Busy, 1.0);
    assert_eq!(large.wait(), Some(Duration::ZERO), "also if they crossed");
}

/// It may not have noticed yet that the last transfer has broken, so it is asked again soon. One that says it
/// again and again is asked less often.
#[test]
fn one_that_is_busy_without_a_transfer_is_asked_less_and_less() {
    for mut side in Side::both() {
        for seconds in [2, 4, 8, 16, 32, 60, 60] {
            let wait = side.fail(&LinkError::Busy, 1.0);
            assert_eq!(wait, Some(seconds * SECOND));
            side.later(seconds * SECOND);
        }
        assert_eq!(side.fail(&LinkError::Busy, 0.0), Some(LONGEST / 2));
        // Also when it is the other one that fetches.
        side.give();
        side.end(None);
        assert_eq!(side.fail(&LinkError::Busy, 1.0), Some(2 * SECOND));
    }
}

#[test]
fn each_failure_doubles_the_wait_up_to_a_minute() {
    for why in [LinkError::Silent, LinkError::Lost] {
        let mut side = Side::new(true);
        for seconds in [1, 2, 4, 8, 16, 32, 60, 60] {
            assert_eq!(side.fail(&why, 1.0), Some(seconds * SECOND));
            side.later(seconds * SECOND);
        }
        assert_eq!(side.fail(&why, 0.0), Some(LONGEST / 2));
    }
}

#[test]
fn a_transfer_that_breaks_waits_as_a_dial_that_fails() {
    let mut side = Side::new(true);
    for seconds in [1, 2, 4] {
        side.fetch();
        assert_eq!(side.end(Some(&LinkError::Lost)), Some(seconds * SECOND));
        side.later(seconds * SECOND);
    }
    side.fetch();
    side.end(None);
    side.fetch();
    let wait = side.end(Some(&LinkError::Lost));
    assert_eq!(wait, Some(SECOND), "one that arrived whole begins it anew");
}

/// It would say the same again.
#[test]
fn a_machine_that_knows_no_files_is_asked_once_a_minute() {
    let mut side = Side::new(true);
    assert_eq!(side.fail(&LinkError::OtherProtocol, 0.0), Some(LONGEST));
}

#[test]
fn after_sleep_nothing_is_left() {
    for mut side in Side::both() {
        side.fail(&LinkError::OtherProtocol, 1.0);
        assert!(side.arrives());
        side.later(SECOND);
        side.turns.start_over(side.now);
        side.fetch();
        assert!(!side.arrives());
        side.turns.start_over(side.now);
        assert_eq!(side.wait(), Some(Duration::ZERO), "no turn is owed");
        side.dial();
        side.turns.start_over(side.now);
        side.dial();
    }
    let [mut small, mut large] = Side::both();
    small.turns.start_over(small.now);
    small.dial();
    assert!(!small.arrives(), "it knows whose key is smaller");
    large.turns.start_over(large.now);
    large.dial();
    assert!(large.arrives());
}
