//! How the last messages of this session began, to show it with an answer. Only in memory: the log never
//! has a text, and this has no `Debug`, so that no error can show one.

use std::collections::VecDeque;
use std::sync::{Mutex, MutexGuard, PoisonError};

use bark_node::MessageId;

use super::shown::clean;

/// How many messages. One to many sessions is one.
const KEPT: usize = 100;
/// How many characters of each.
const START: usize = 80;

#[derive(Default)]
pub struct Own(Mutex<VecDeque<(Vec<MessageId>, String)>>);

impl Own {
    /// `ids` are those of its copies. Call `settle` once it is known what became of them.
    pub fn note(&self, mut ids: Vec<MessageId>, start: Option<String>) {
        let Some(start) = start else { return };
        // As an older node would have sent them, so that an answer fits whichever node runs.
        ids.iter_mut().for_each(|id| *id = id.for_older());
        self.lock().push_back((ids, start));
    }

    /// Forgets the copies that nobody gets, and only then the oldest messages: what was not sent pushes
    /// nothing out.
    pub fn settle(&self, unsent: &[MessageId]) {
        let mut own = self.lock();
        for (ids, _) in own.iter_mut() {
            ids.retain(|id| !unsent.iter().any(|other| other.for_older() == *id));
        }
        own.retain(|(ids, _)| !ids.is_empty());
        let extra = own.len().saturating_sub(KEPT);
        own.drain(..extra);
    }

    pub fn start_of(&self, id: MessageId) -> Option<String> {
        let own = self.lock();
        let sent = own.iter().find(|(ids, _)| ids.contains(&id.for_older()));
        sent.map(|(_, start)| start.clone())
    }

    fn lock(&self) -> MutexGuard<'_, VecDeque<(Vec<MessageId>, String)>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// As the inbox can show it. `None` if there is nothing to see. In a text of its own, because one that is
/// only cut keeps its whole memory.
pub fn start(text: &str) -> Option<String> {
    let (text, _) = clean(text);
    let mut start: String = text.chars().take(START).collect();
    if start.len() < text.len() {
        start.push('…');
    }
    (!start.trim().is_empty()).then_some(start)
}
