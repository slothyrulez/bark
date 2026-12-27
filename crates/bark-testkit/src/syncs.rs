//! How often the database waits for the disk. On a slow disk each time may take seconds, and the node answers nobody
//! meanwhile.

use std::sync::atomic::{AtomicUsize, Ordering};

use tracing::span::{Attributes, Id, Record};
use tracing::subscriber::{DefaultGuard, set_default};
use tracing::{Event, Metadata, Subscriber};

/// Turso says so each time, with a span of this name, from the part that calls the system. Its other parts say it too,
/// but not each of them.
fn is_sync(it: &Metadata<'_>) -> bool {
    it.is_span() && it.name() == "sync" && it.target() == "turso_core::io::unix"
}

struct Counts(&'static AtomicUsize);

impl Subscriber for Counts {
    fn enabled(&self, it: &Metadata<'_>) -> bool {
        is_sync(it)
    }

    fn new_span(&self, _: &Attributes<'_>) -> Id {
        self.0.fetch_add(1, Ordering::Relaxed);
        Id::from_u64(1)
    }

    fn record(&self, _: &Id, _: &Record<'_>) {}
    fn record_follows_from(&self, _: &Id, _: &Id) {}
    fn event(&self, _: &Event<'_>) {}
    fn enter(&self, _: &Id) {}
    fn exit(&self, _: &Id) {}
}

/// Adds to `number` each time that a database of this thread syncs one of its files, for as long as what it returns is there.
#[must_use]
pub fn count(number: &'static AtomicUsize) -> DefaultGuard {
    set_default(Counts(number))
}
