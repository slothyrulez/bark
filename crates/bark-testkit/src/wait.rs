//! Waiting for something to become true, against a deadline — never a bare
//! fixed sleep (a sleep is either too short under load or slow every time).

use std::time::{Duration, Instant};

/// How long a test waits for something before it fails.
pub const DEADLINE: Duration = Duration::from_secs(5);
/// How often a wait checks again.
pub const INTERVAL: Duration = Duration::from_millis(10);

/// Check `ok` every [`INTERVAL`] until it's true; panic naming `what` after
/// [`DEADLINE`].
pub fn poll_until(what: &str, ok: impl FnMut() -> bool) {
    poll_until_for(what, DEADLINE, ok);
}

/// [`poll_until`], with its own deadline.
pub fn poll_until_for(what: &str, deadline: Duration, mut ok: impl FnMut() -> bool) {
    let until = Instant::now() + deadline;
    loop {
        if ok() {
            return;
        }
        assert!(Instant::now() < until, "timed out waiting for {what}");
        std::thread::sleep(INTERVAL);
    }
}

/// [`poll_until`] for a value: the first `Some` that `get` returns.
pub fn poll_for<T>(what: &str, mut get: impl FnMut() -> Option<T>) -> T {
    let mut found = None;
    poll_until(what, || {
        found = get();
        found.is_some()
    });
    found.expect("poll_until returned")
}
