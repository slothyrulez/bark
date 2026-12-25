//! Waiting for something to become true, against a deadline — never a bare
//! fixed sleep (a sleep is either too short under load or slow every time).

use std::time::{Duration, Instant};

/// How long a test waits for something that takes long by itself, before it fails: a process with
/// pauses of its own, a bad network, a node that waits for another machine. Under the two minutes
/// after which nextest ends a test, with room for the clean-up after it.
pub const LONG: Duration = Duration::from_secs(30);

/// How long a test waits for something that will come, before it fails. As long as [`LONG`], because on
/// a busy machine much comes late, and a wait costs nothing when it comes at once. These two are the
/// limits of this kind: a test that needs another one says why. Neither is for a test that means "this
/// takes at most so long".
///
/// `BARK_TEST_DEADLINE` gives another number of seconds when the testkit is built. A mutation run
/// takes 5: nearly every fault that it catches is a wait that runs out. Its first run, without a
/// fault, has the whole suite with these 5 seconds. So a bark that has become slow where a test only
/// waits, and does not say "at once", goes red there. That is why the 5 are worth keeping.
pub const DEADLINE: Duration = Duration::from_secs(match option_env!("BARK_TEST_DEADLINE") {
    Some(seconds) => match u64::from_str_radix(seconds, 10) {
        Ok(seconds) => seconds,
        Err(_) => panic!("BARK_TEST_DEADLINE is not a number of seconds"),
    },
    None => LONG.as_secs(),
});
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
