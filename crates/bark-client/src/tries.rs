//! How often a session is woken for the same mail when its extension does not say what became of that. Each time may have
//! put a line into the session, and that is a turn that its user pays for. Or none did, and nobody tells the session.

use std::time::{Duration, Instant};

/// Between two times that an extension is started which said "not yet" or nothing in time.
pub const NOT_YET: Duration = Duration::from_secs(60);
/// So often by itself, and once more after a later call.
const TRIES: u32 = 3;

/// It counts the wakes without an answer for the mail that the node told of last. Its caller has the clock.
#[derive(Debug, Default)]
pub struct Tries {
    mail: Mail,
    /// The position of the newest message of it, if the node says that.
    newest: Option<i64>,
    unanswered: u32,
    /// When the last of them ended.
    last: Option<Instant>,
    /// Since then.
    has_called: bool,
    /// Since then the extension has said that it wakes.
    would: bool,
    /// One "no" of the extension does not count.
    no_may_pass: bool,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
enum Mail {
    /// None, or the session knows of it.
    #[default]
    Nothing,
    /// The node, and every one that comes after it, tells of it until it has heard that the session was told.
    Untold,
    /// No node tells of it any more.
    Told,
}

/// What to do about the mail.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Try {
    Now,
    /// Not before that.
    At(Instant),
    /// Not again by itself: the node is to hear that it counts as told.
    Enough,
    /// Nothing, for as long as nothing else happens.
    Nothing,
}

impl Tries {
    /// The node has told of mail, and this is the position of the newest message that is to wake. While it has not heard that
    /// the session was told, that is the same mail, also when it is another node by now. Only with a later message has new mail
    /// come, which nobody was woken for. An older node does not say which is the newest: then it is the same mail.
    pub fn mail(&mut self, newest: Option<i64>) {
        let is_known = self.mail == Mail::Untold;
        let has_later = self
            .newest
            .zip(newest)
            .is_some_and(|(known, its)| its > known);
        if !is_known || has_later {
            *self = Self {
                mail: Mail::Untold,
                // The session may have been told a moment ago.
                last: self.last.filter(|_| is_known),
                ..Self::default()
            };
        }
        // The newest may have run out since.
        self.newest = self.newest.max(newest);
    }

    /// A wake has ended, and the session may have been told or not.
    pub fn unanswered(&mut self, now: Instant) {
        self.unanswered += 1;
        self.last = Some(now);
        self.has_called = false;
        self.would = false;
    }

    /// The node has heard that the mail counts as told.
    pub fn told(&mut self) {
        self.mail = Mail::Told;
    }

    /// The session has listed its inbox, or a wake has said what became of it.
    pub fn is_over(&mut self) {
        *self = Self {
            last: self.last,
            ..Self::default()
        };
    }

    /// The session has called something else.
    pub fn called(&mut self) {
        self.has_called = true;
    }

    /// The extension has said that it wakes.
    pub fn would_wake(&mut self) {
        self.would = true;
    }

    /// The last wake said nothing certain, so the extension has to say anew whether it wakes. One "no" may be about the same
    /// moment: an update has taken the agent program away, say.
    pub fn asks_anew(&mut self) {
        self.no_may_pass = true;
    }

    /// The extension has said that it does not wake. Whether that is not the last word: the next "no" is.
    pub fn may_pass(&mut self) -> bool {
        std::mem::take(&mut self.no_may_pass)
    }

    /// When the last wake without an answer ended, since the last new mail.
    pub fn last(&self) -> Option<Instant> {
        self.last
    }

    /// Whether the node will tell of this mail again.
    pub fn goes_on(&self) -> bool {
        self.mail == Mail::Untold && self.unanswered > 0
    }

    /// Whether only a call is waited for. The mail counts as told, but if the session calls something and has not listed,
    /// nobody else would name that mail to it.
    pub fn waits_for_a_call(&self) -> bool {
        self.mail == Mail::Told && self.unanswered == TRIES
    }

    pub fn next(&self, now: Instant) -> Try {
        self.next_after(now, NOT_YET)
    }

    /// The same with another time than [`NOT_YET`] between two of them.
    pub fn next_after(&self, now: Instant, pause: Duration) -> Try {
        let is_owed = match self.mail {
            Mail::Nothing => false,
            Mail::Untold if self.unanswered >= TRIES => return Try::Enough,
            Mail::Untold => true,
            Mail::Told => self.waits_for_a_call() && self.has_called && self.would,
        };
        match self.last.map(|last| last + pause) {
            _ if !is_owed => Try::Nothing,
            Some(at) if at > now => Try::At(at),
            _ => Try::Now,
        }
    }
}
