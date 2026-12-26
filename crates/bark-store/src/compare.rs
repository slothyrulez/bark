//! Whether the two tables of messages, which `bark log` shows, say the same as the history.
//!
//! It reads what they hold, not what `bark log` makes of it: that says of a message that it expired before the step
//! is written. Sizes, answers and broadcasts are not in the history, so nobody can compare them.
//!
//! The history drops its oldest steps, and the clock may have been wrong. So whether a step may be missing goes by the
//! order, not by the time: nothing that is older than it may still be there.

use std::collections::{HashMap, HashSet};

use bark_proto::{Break, MachineKey, MessageId, Why};
use turso::{Connection, Row};

use crate::StoreError;
use crate::history::{Ends, Entry};
use crate::mailbox::State;
use crate::store::KEPT;
use crate::values::{milliseconds, word};

/// A clock may be wrong by this much, and nothing shows it.
const SLACK: i64 = 24 * 60 * 60 * 1000;

/// 2026-12-24. Every bark that was released has a history. A message from an older one may have no steps in it, and
/// nobody can tell it from one that somebody put in.
const ALL_HAVE_ONE: i64 = 1_798_070_400_000;

/// The kind of a step that no history has, for a row that bark does not write.
const IMPOSSIBLE: &str = "";

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Table {
    Outbox,
    Inbox,
}

/// The other machine and the id, as they are written.
type Key = (Table, String, String);

/// A step in the history.
struct Noted {
    position: i64,
    at: i64,
    kind: String,
    reason: String,
    from: String,
    to: String,
}

impl Noted {
    fn is_end(&self) -> bool {
        ["acked", "expired", "refused"].contains(&self.kind.as_str())
    }
}

/// The steps in the history that are about messages.
#[derive(Default)]
pub struct Steps {
    of: HashMap<Key, Vec<Noted>>,
    /// The time of each step in the history, by position.
    times: Vec<(i64, i64)>,
}

impl Steps {
    pub fn add(&mut self, entry: Entry) {
        self.times.push((entry.position, entry.at));
        let table = match entry.way.as_str() {
            "sent" => Table::Outbox,
            "received" => Table::Inbox,
            // About a name or a pairing.
            _ => return,
        };
        let key = (table, entry.machine, entry.id);
        self.of.entry(key).or_default().push(Noted {
            position: entry.position,
            at: entry.at,
            kind: entry.kind,
            reason: entry.reason,
            from: entry.from,
            to: entry.to,
        });
    }

    fn of(&self, key: &Key) -> &[Noted] {
        self.of.get(key).map_or(&[], Vec::as_slice)
    }

    fn has(&self, key: &Key, kind: &str) -> bool {
        self.of(key).iter().any(|step| step.kind == kind)
    }

    /// How a message ended. One between two sessions here ends in the mailbox, if it came that far.
    fn end(&self, (_, machine, id): &Key) -> Option<&Noted> {
        let in_table = |table| {
            let steps = self.of(&(table, machine.clone(), id.clone()));
            steps.iter().find(|step| step.is_end())
        };
        in_table(Table::Outbox).or_else(|| in_table(Table::Inbox))
    }

    /// Whether a message that ended with this step may be gone by now.
    fn is_forgotten(&self, end: &Noted, now: i64) -> bool {
        if end.at > now || end.at <= now - milliseconds(KEPT) + SLACK {
            return true;
        }
        // A later step with an earlier time: the clock was ahead and was set right, and nobody knows when.
        let later = self.times.iter().rev();
        let mut later = later.take_while(|(position, _)| *position > end.position);
        later.any(|(_, at)| *at < end.at)
    }
}

/// A step that one of the tables shows.
struct Shown {
    kind: String,
    /// `None` if the history has another time. Else it has the same one, or a later one: the sweep sets back what a
    /// clock wrote while it was ahead, and the history never changes.
    at: Option<i64>,
    /// `None` if the history does not have it.
    reason: Option<String>,
}

/// The first message that the tables and the history do not have the same of. `own` is this machine.
pub async fn differs(
    connection: &Connection,
    own: &MachineKey,
    now: i64,
    ends: &Ends,
    steps: &Steps,
) -> Result<Option<Break>, StoreError> {
    let own = own.to_string();
    let mut there = HashSet::new();
    // A message has its first step in the history, and so has each one that came after it.
    let (mut has_older_sent, mut has_older_received) = (false, false);
    let sql =
        "SELECT to_machine, id, from_session, to_session, state, ended_at, queued_at, delivered_at,
            held_for, reason
        FROM outbox ORDER BY position";
    let mut rows = connection.query(sql, ()).await?;
    while let Some(row) = rows.next().await? {
        let key: Key = (Table::Outbox, row.get(0)?, row.get(1)?);
        has_older_sent |= steps.has(&key, "queued");
        let end = Some(&key)
            .filter(|key| key.1 == own)
            .map(|key| steps.end(key));
        if let Some(why) = compare(
            &row,
            sent(&row, end).ok(),
            has_older_sent,
            ends,
            steps.of(&key),
        ) {
            return Ok(Some(said(&key, why, steps.of(&key))));
        }
        there.insert(key);
    }
    let sql =
        "SELECT from_machine, id, from_session, to_session, state, ended_at, arrived_at, listed_at
        FROM inbox ORDER BY position";
    let mut rows = connection.query(sql, ()).await?;
    while let Some(row) = rows.next().await? {
        let key: Key = (Table::Inbox, row.get(0)?, row.get(1)?);
        let is_here = key.1 == own;
        let has_older = if is_here {
            let sent = (Table::Outbox, key.1.clone(), key.2.clone());
            let is_queued = steps.has(&sent, "queued");
            // The outbox keeps it for as long as this one. If it does not have it, nobody sent it.
            if !is_queued && !there.contains(&sent) && !ends.may_lack(row.get(6).ok()) {
                return Ok(Some(said(&key, Why::Extra, steps.of(&key))));
            }
            is_queued
        } else {
            has_older_received |= steps.has(&key, "arrived");
            has_older_received
        };
        let shown = received(&row, is_here).ok();
        if let Some(why) = compare(&row, shown, has_older, ends, steps.of(&key)) {
            return Ok(Some(said(&key, why, steps.of(&key))));
        }
        there.insert(key);
    }
    let gone = steps.of.iter().filter(|(key, _)| {
        let end = steps.end(key);
        !there.contains(*key) && !end.is_some_and(|end| steps.is_forgotten(end, now))
    });
    let first = gone.min_by_key(|(_, noted)| noted[0].position);
    Ok(first.map(|(key, noted)| said(key, Why::Missing, noted)))
}

impl Ends {
    /// Whether the history may be without a step from then, if it has none that is older.
    fn may_lack(&self, at: Option<i64>) -> bool {
        self.cut > 0 || at.is_none_or(|at| at < ALL_HAVE_ONE)
    }
}

fn said((_, _, id): &Key, why: Why, noted: &[Noted]) -> Break {
    Break {
        // For an older bark, which knows no message here.
        position: noted.first().map_or(0, |step| step.position),
        why,
        message: id.parse::<MessageId>().ok(),
    }
}

fn step(kind: &str, at: i64) -> Shown {
    Shown {
        kind: kind.into(),
        at: Some(at),
        reason: None,
    }
}

/// The steps of a message in the inbox, in their order. `Err` if a value is of a type that bark does not write.
fn received(row: &Row, is_here: bool) -> Result<Vec<Shown>, turso::Error> {
    let (state, ended_at): (String, Option<i64>) = (row.get(4)?, row.get(5)?);
    let (arrived_at, listed_at): (i64, Option<i64>) = (row.get(6)?, row.get(7)?);
    let mut steps = Vec::new();
    // Of one from here the outbox says that it was delivered.
    if !is_here {
        steps.push(step("arrived", arrived_at));
    }
    steps.extend(listed_at.map(|at| step("listed", at)));
    match ended_at {
        Some(at) => steps.push(step(&state, at)),
        None if state != word(State::Waiting) => steps.push(step(IMPOSSIBLE, 0)),
        None => {}
    }
    Ok(steps)
}

/// The same for the outbox. `end` is what the history says of the end of one between two sessions here.
fn sent(row: &Row, end: Option<Option<&Noted>>) -> Result<Vec<Shown>, turso::Error> {
    let (state, ended_at): (String, Option<i64>) = (row.get(4)?, row.get(5)?);
    let (queued_at, delivered_at): (i64, Option<i64>) = (row.get(6)?, row.get(7)?);
    let (held_for, reason): (Option<String>, Option<String>) = (row.get(8)?, row.get(9)?);
    let mut steps = vec![step("queued", queued_at)];
    steps.extend(held_for.map(|reason| Shown {
        kind: "held_back".into(),
        // It is tried again and again, and only the first time is in the history.
        at: None,
        reason: Some(reason),
    }));
    steps.extend(delivered_at.map(|at| step("delivered", at)));
    let open = match delivered_at {
        Some(_) => "delivered",
        None => "queued",
    };
    match (ended_at, end) {
        // It ended in the mailbox, a moment before the outbox heard of it. That step may be dropped already.
        (Some(_), Some(end)) if delivered_at.is_some() => {
            if end.is_some_and(|end| end.kind != state) {
                steps.push(step(IMPOSSIBLE, 0));
            }
        }
        (Some(at), _) => steps.push(Shown {
            // The table says why one expired that waited behind another, and the history does not.
            reason: (state == "refused").then(|| reason.unwrap_or_default()),
            ..step(&state, at)
        }),
        (None, _) if state != open => steps.push(step(IMPOSSIBLE, 0)),
        (None, _) => {}
    }
    Ok(steps)
}

/// What is wrong with a message that is in a table. `has_older` says that the history still has an older step, so it
/// has to have all of these.
fn compare(
    row: &Row,
    shown: Option<Vec<Shown>>,
    has_older: bool,
    ends: &Ends,
    noted: &[Noted],
) -> Option<Why> {
    let wrong = match noted {
        [] => Why::Extra,
        _ => Why::Changed,
    };
    let Some(shown) = shown else {
        return Some(wrong);
    };
    let name = |column| row.get::<String>(column).unwrap_or_default();
    let names = (name(2), name(3));
    let are_shown = noted.iter().all(|noted| {
        (&noted.from, &noted.to) == (&names.0, &names.1)
            && shown.iter().any(|step| step.kind == noted.kind)
    });
    let mut has_older = has_older;
    let are_noted = shown.iter().all(|step| {
        // The last one: it may be held back for one reason after the other.
        let Some(noted) = noted.iter().rfind(|noted| noted.kind == step.kind) else {
            return ends.may_lack(step.at) && !has_older && step.kind != IMPOSSIBLE;
        };
        has_older = true;
        let same_reason = step
            .reason
            .as_ref()
            .is_none_or(|reason| *reason == noted.reason);
        same_reason && step.at.is_none_or(|at| at <= noted.at)
    });
    (!are_shown || !are_noted).then_some(wrong)
}
