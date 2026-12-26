//! When the mailbox of a session that has ended may close.

use std::collections::HashMap;
use std::time::Duration;

use bark_proto::SessionName;
use tokio::time::Instant;

use crate::{Holder, Process};

/// How long after the end of a session. Until then nobody else gets the name, so somebody who starts the program
/// again finds all as it was.
const AFTER: Duration = Duration::from_secs(60);

/// After a start of the node, for a mailbox from an older bark, which did not say whose it is. Every session that
/// runs is back by then.
const UNKNOWN: Duration = Duration::from_secs(5 * 60);

/// A session has ended when the process that lasts as long as it has. That a connection ended says nothing: the
/// node was started again, or its server.
pub struct Closing {
    /// When the node first saw that the session of a mailbox had ended, by the number of the mailbox. This clock
    /// stops while the machine sleeps.
    since: HashMap<i64, Instant>,
    after: Duration,
    /// From when on a mailbox of nobody known counts as one whose session has ended.
    unknown: Instant,
    has_ended: Box<dyn Fn(Process) -> bool + Send + Sync>,
}

impl Closing {
    pub fn new() -> Self {
        Self::with(AFTER, UNKNOWN, Process::has_ended)
    }

    pub fn with(
        after: Duration,
        unknown: Duration,
        has_ended: impl Fn(Process) -> bool + Send + Sync + 'static,
    ) -> Self {
        Self {
            since: HashMap::new(),
            after,
            unknown: Instant::now() + unknown,
            has_ended: Box::new(has_ended),
        }
    }

    /// How often to look.
    pub fn every(&self) -> Duration {
        self.after / 6
    }

    /// Whether the session that had a mailbox last has ended, as far as anybody can know.
    pub fn has_ended(&self, holder: Option<Holder>) -> bool {
        match holder {
            Some(its) => (self.has_ended)(its.session),
            None => Instant::now() >= self.unknown,
        }
    }

    /// Of these mailboxes, which no connected session has, those whose session ended long enough ago. All of them
    /// again each time, for as long as they are there: what keeps one open may end.
    pub fn due(&mut self, absent: Vec<(i64, SessionName, Option<Holder>)>) -> Vec<SessionName> {
        let now = Instant::now();
        let mut since = HashMap::new();
        let mut due = Vec::new();
        for (mailbox, name, holder) in absent {
            if !self.has_ended(holder) {
                continue;
            }
            let first = self.since.get(&mailbox).copied().unwrap_or(now);
            since.insert(mailbox, first);
            if now.duration_since(first) >= self.after {
                due.push(name);
            }
        }
        // Whoever is back, or runs after all, begins anew.
        self.since = since;
        due
    }
}
