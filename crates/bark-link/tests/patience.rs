//! How long to wait for a machine that is slow. With the time made up.

use std::time::{Duration, Instant};

use bark_link::Patience;

const MINUTE: Duration = Duration::from_secs(60);

#[test]
fn one_that_does_nothing_is_given_up_after_a_minute() {
    let start = Instant::now();
    let mut patience = Patience::new(start, 7);
    assert_eq!(patience.until(), start + MINUTE);
    assert!(!patience.goes_on(start + MINUTE, 7));
}

#[test]
fn one_that_moves_in_every_minute_may_take_as_long_as_it_likes() {
    let start = Instant::now();
    let mut patience = Patience::new(start, 0);
    for minutes in 1..=100 {
        assert_eq!(patience.until(), start + minutes * MINUTE);
        assert!(patience.goes_on(patience.until(), u64::from(minutes)));
    }
    assert!(!patience.goes_on(patience.until(), 100), "it has stopped");
}

#[test]
fn there_can_be_an_end_however_much_moves() {
    let start = Instant::now();
    let mut patience = Patience::new(start, 0).at_most(3 * MINUTE / 2);
    assert_eq!(patience.until(), start + MINUTE);
    assert!(patience.goes_on(patience.until(), 1));
    let end = start + 3 * MINUTE / 2;
    assert_eq!(patience.until(), end);
    assert!(!patience.goes_on(end, 2));
    let short = Patience::new(start, 0).at_most(MINUTE / 2);
    assert_eq!(short.until(), start + MINUTE / 2);
}
