//! How the last messages of this session began, to show it with an answer. Only in memory: the log never
//! has a text, and this has no `Debug`, so that no error can show one.

use std::collections::VecDeque;
use std::sync::{Mutex, PoisonError};

use bark_node::MessageId;

use super::shown::clean;

/// How many messages. One to many sessions is one.
const KEPT: usize = 100;
/// How many characters of each.
const START: usize = 80;

#[derive(Default)]
pub struct Own(Mutex<VecDeque<(Vec<MessageId>, String)>>);

impl Own {
    /// `ids` are those of its copies.
    pub fn note(&self, ids: Vec<MessageId>, start: String) {
        let mut own = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if own.len() == KEPT {
            own.pop_front();
        }
        own.push_back((ids, start));
    }

    pub fn start_of(&self, id: MessageId) -> Option<String> {
        let own = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let sent = own.iter().find(|(ids, _)| ids.contains(&id));
        sent.map(|(_, start)| start.clone())
    }
}

/// As the inbox can show it.
pub fn start(text: &str) -> String {
    let (mut text, _) = clean(text);
    if let Some((end, _)) = text.char_indices().nth(START) {
        text.truncate(end);
        text.push('…');
    }
    text
}
