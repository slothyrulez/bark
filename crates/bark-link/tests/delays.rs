//! How often and how long a machine may say that the next piece takes a while. With the time made up.

use std::time::{Duration, Instant};

use bark_link::{Delays, LinkError};

const SECOND: Duration = Duration::from_secs(1);

#[test]
fn an_honest_machine_may_ask_for_ten_minutes() {
    let start = Instant::now();
    let mut delays = Delays::new(start);
    let mut delay = delays.wait();
    for seconds in (0..600).step_by(5) {
        assert_eq!(delay.asks(start + seconds * SECOND), Ok(()), "{seconds}");
    }
    let late = start + 600 * SECOND;
    assert_eq!(delay.asks(late), Err(LinkError::Silent));
}

/// It could give all that came before at once.
#[test]
fn the_ten_minutes_begin_when_it_first_asks() {
    let start = Instant::now();
    let mut delays = Delays::new(start);
    let mut delay = delays.wait();
    for minutes in [11, 20] {
        assert_eq!(delay.asks(start + minutes * 60 * SECOND), Ok(()));
    }
    let late = start + 21 * 60 * SECOND;
    assert_eq!(delay.asks(late), Err(LinkError::Silent));
}

#[test]
fn each_piece_has_its_own_ten_minutes() {
    let start = Instant::now();
    let mut delays = Delays::new(start);
    for minutes in [0, 9, 18, 27] {
        assert_eq!(delays.wait().asks(start + minutes * 60 * SECOND), Ok(()));
    }
}

#[test]
fn more_than_one_in_a_second_are_too_many() {
    let start = Instant::now();
    let mut delays = Delays::new(start);
    let mut delay = delays.wait();
    assert_eq!(delay.asks(start), Ok(()));
    assert_eq!(delay.asks(start + SECOND), Ok(()));
    // Also when pieces come between them.
    let early = start + 2 * SECOND - Duration::from_millis(1);
    assert_eq!(delays.wait().asks(early), Err(LinkError::OtherProtocol));
}

/// This side was slow to read, and finds all that was said meanwhile.
#[test]
fn what_was_said_over_a_minute_may_be_read_at_once() {
    let start = Instant::now();
    let mut delays = Delays::new(start);
    let mut delay = delays.wait();
    let now = start + 60 * SECOND;
    for _ in 0..12 {
        assert_eq!(delay.asks(now), Ok(()));
    }
}
