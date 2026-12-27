use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime};

/// A clock that the test moves, for a node's store. The number is how many seconds it is ahead.
pub fn movable() -> (
    Arc<AtomicU64>,
    impl Fn() -> SystemTime + Send + Sync + 'static,
) {
    let ahead = Arc::new(AtomicU64::new(0));
    let its = ahead.clone();
    let clock = move || SystemTime::now() + Duration::from_secs(its.load(Ordering::Relaxed));
    (ahead, clock)
}
