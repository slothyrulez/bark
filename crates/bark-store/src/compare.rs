//! Whether the two tables of messages, which `bark log` shows, say the same as the history.
//!
//! It reads what they hold, not what `bark log` makes of it: that says of a message that it expired before the step
//! is written. Sizes, answers and broadcasts are not in the history, so nobody can compare them.
//!
//! The clock may have been wrong, so nothing here goes by the time. The history drops its oldest steps: one may be missing
//! if nothing that is older than it is still there. And a message is never forgotten before its last step was dropped, so
//! each one that the history has a step of is in the tables.

use std::collections::{HashMap, HashSet};

use bark_proto::{Break, MachineKey, MessageId, Why};
use turso::{Connection, Row};

use crate::StoreError;
use crate::history::{Ends, Entry};
use crate::mailbox::State;
use crate::values::word;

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
}

impl Steps {
    pub fn add(&mut self, entry: Entry) {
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
}

/// One between two sessions here ends in its mailbox, if it came that far. Its outbox hears of that later, or never: the
/// node may stop after each step, and then the outbox ends it by itself, without a step.
struct InMailbox<'a> {
    /// `None` if it is not there, or not any more.
    state: Option<&'a str>,
    steps: &'a [Noted],
}

impl InMailbox<'_> {
    fn has_come(&self) -> bool {
        self.state.is_some() || !self.steps.is_empty()
    }

    /// Whether the outbox may say that it ended like this.
    fn fits(&self, state: &str, is_delivered: bool) -> bool {
        let noted = self.steps.iter().find(|step| step.is_end());
        let ended = self.state.or(noted.map(|step| step.kind.as_str()));
        // That it was delivered, and that it was acknowledged, the outbox knows only from the mailbox.
        !(is_delivered || state == word(State::Acked)) || ended == Some(state)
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
    ends: &Ends,
    steps: &Steps,
) -> Result<Option<Break>, StoreError> {
    let own = own.to_string();
    let mut there = HashSet::new();
    let mut in_mailboxes: HashMap<String, String> = HashMap::new();
    let sql = "SELECT id, state FROM inbox WHERE from_machine = ?1";
    let mut rows = connection.query(sql, (own.as_str(),)).await?;
    while let Some(row) = rows.next().await? {
        // Whatever else is in it, there is one. The second walk says what is wrong with it.
        if let Ok(id) = row.get(0) {
            in_mailboxes.insert(id, row.get(1).unwrap_or_default());
        }
    }
    // A message has its first step in the history, and so has each one that came after it.
    let (mut has_older_sent, mut has_older_received) = (false, false);
    let sql =
        "SELECT to_machine, id, from_session, to_session, state, ended_at, queued_at, delivered_at,
            held_for, reason, position
        FROM outbox ORDER BY position";
    let mut rows = connection.query(sql, ()).await?;
    while let Some(row) = rows.next().await? {
        let Some(key) = key_in(&row, Table::Outbox) else {
            return Ok(Some(NO_ID));
        };
        has_older_sent |= steps.has(&key, "queued");
        let arrived = (Table::Inbox, key.1.clone(), key.2.clone());
        let mailbox = (key.1 == own).then(|| InMailbox {
            state: in_mailboxes.get(&key.2).map(String::as_str),
            steps: steps.of(&arrived),
        });
        // A mailbox keeps it at least until the outbox knows how it ended.
        let is_lost = mailbox.as_ref().is_some_and(|it| it.state.is_none())
            && row.get::<String>(4).is_ok_and(|state| state == "delivered");
        let shown = sent(&row, mailbox.as_ref(), steps.of(&key)).ok();
        let shown = shown.filter(|_| is_placed(&row, 10));
        let differs = compare(&row, shown, has_older_sent, ends, steps.of(&key));
        if let Some(why) = differs.or(is_lost.then_some(Why::Missing)) {
            return Ok(Some(said(&key, why, steps.of(&key))));
        }
        there.insert(key);
    }
    let sql =
        "SELECT from_machine, id, from_session, to_session, state, ended_at, arrived_at, listed_at,
            position
        FROM inbox ORDER BY position";
    let mut rows = connection.query(sql, ()).await?;
    while let Some(row) = rows.next().await? {
        let Some(key) = key_in(&row, Table::Inbox) else {
            return Ok(Some(NO_ID));
        };
        let is_here = key.1 == own;
        let has_older = if is_here {
            let sent = (Table::Outbox, key.1.clone(), key.2.clone());
            // Before somebody lists it, it has no step of its own to compare the names with.
            if !steps.of(&sent).iter().all(|noted| has_names(&row, noted)) {
                return Ok(Some(said(&key, Why::Changed, steps.of(&sent))));
            }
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
        let shown = shown.filter(|_| is_placed(&row, 8));
        if let Some(why) = compare(&row, shown, has_older, ends, steps.of(&key)) {
            return Ok(Some(said(&key, why, steps.of(&key))));
        }
        there.insert(key);
    }
    let gone = steps.of.iter().filter(|(key, noted)| {
        !there.contains(*key) && noted.iter().any(|step| step.position > ends.gap)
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

/// For a message in the tables with an id that is none, or without a machine: bark writes no such row.
const NO_ID: Break = Break {
    position: 0,
    why: Why::Changed,
    message: None,
};

fn key_in(row: &Row, table: Table) -> Option<Key> {
    let (machine, id): (String, String) = (row.get(0).ok()?, row.get(1).ok()?);
    id.parse::<MessageId>().ok()?;
    Some((table, machine, id))
}

fn has_names(row: &Row, noted: &Noted) -> bool {
    let is = |column, name: &str| row.get::<String>(column).is_ok_and(|it| it == name);
    is(2, &noted.from) && is(3, &noted.to)
}

/// The database counts the rows from 1 on.
fn is_placed(row: &Row, column: usize) -> bool {
    row.get::<i64>(column).is_ok_and(|position| position > 0)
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

/// The same for the outbox. `mailbox` is of one between two sessions here, and `noted` is what the history has of it.
fn sent(
    row: &Row,
    mailbox: Option<&InMailbox>,
    noted: &[Noted],
) -> Result<Vec<Shown>, turso::Error> {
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
    let has = |is: fn(&Noted) -> bool| noted.iter().any(is);
    match (ended_at, mailbox) {
        (Some(_), Some(mailbox)) if mailbox.has_come() && !has(Noted::is_end) => {
            if !mailbox.fits(&state, delivered_at.is_some()) {
                steps.push(step(IMPOSSIBLE, 0));
            }
        }
        // An older bark forgot it in the mailbox, and the step that ended it there was dropped. It may be older than the
        // one that says that it was delivered, but never than the first one.
        (Some(_), Some(_)) if delivered_at.is_some() && !has(|step| step.kind == "queued") => {}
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
    let are_shown = noted
        .iter()
        .all(|noted| has_names(row, noted) && shown.iter().any(|step| step.kind == noted.kind));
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
