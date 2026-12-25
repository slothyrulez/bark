//! The waits themselves: they end when they should and say why.

use std::time::{Duration, Instant};

use bark_testkit::wait::{DEADLINE, LONG, poll_for, poll_until, poll_until_for};

#[test]
fn a_wait_returns_as_soon_as_its_condition_holds() {
    let mut checks = 0;
    poll_until("the third check", || {
        checks += 1;
        checks == 3
    });
    assert_eq!(checks, 3);
    let mut n = 0;
    assert_eq!(
        poll_for("a value", || {
            n += 1;
            (n == 2).then_some("found")
        }),
        "found"
    );
}

#[test]
fn a_wait_gives_up_at_its_deadline_naming_what_it_waited_for() {
    let started = Instant::now();
    let failed = std::panic::catch_unwind(|| {
        poll_until_for("the impossible", Duration::from_millis(50), || false)
    });
    let message = *failed.unwrap_err().downcast::<String>().unwrap();
    assert_eq!(message, "timed out waiting for the impossible");
    assert!(started.elapsed() >= Duration::from_millis(50));
    assert!(started.elapsed() < Duration::from_secs(2), "promptly");
}

/// A mutation run asks for a shorter limit, and it is built in. A cache of the compiler must not hand
/// this run the testkit of another one.
#[test]
fn the_common_limit_is_the_one_that_this_run_asks_for() {
    let asked = std::env::var("BARK_TEST_DEADLINE").map(|seconds| seconds.parse().unwrap());
    assert_eq!(DEADLINE, asked.map_or(LONG, Duration::from_secs));
}
