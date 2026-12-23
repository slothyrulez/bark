//! Every step of every message, in rows that are only added. Each row has the hash of the one before
//! in its own, so a row that is changed, removed or put in shows.

use std::fmt;

use serde::{Deserialize, Serialize};
use turso::{Connection, IntoParams, Row};

use crate::values::{count, first, size, unreadable, word};
use crate::{Step, Store, StoreError};

/// Of the digest of a row. A change of the form needs another label.
const LABEL: &[u8] = b"bark history 1\0";

const COLUMNS: &str = "position, at, kind, reason, id, way, machine, from_session, to_session,
    digest, hash";

type Hash = [u8; 32];

/// More steps than there can ever be. A number that is not below it was not written by bark, and
/// counts as none: adding to it might overflow.
const TOO_MANY: i64 = 1 << 60;

/// One row. What it does not have is empty.
#[doc(hidden)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// 1 is the first. No number is left out.
    pub position: i64,
    /// What this machine's clock said then. It is never corrected.
    pub at: i64,
    pub kind: String,
    pub reason: String,
    pub id: String,
    /// `sent` for a step in the outbox, `received` for one in a mailbox.
    pub way: String,
    /// The other machine. For a message between two sessions here it is this one.
    pub machine: String,
    pub from: String,
    pub to: String,
    pub digest: Hash,
    pub hash: Hash,
}

/// What a check of the history found.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Checked {
    /// How many rows there are.
    pub steps: usize,
    /// When the oldest was written, in milliseconds since 1970.
    pub since: Option<i64>,
    /// The first place where the chain does not fit.
    pub broken: Option<Break>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Break {
    /// The number of the row.
    pub position: i64,
    pub why: Why,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Why {
    /// It is not as it was written, or does not follow from the one before.
    Changed,
    Missing,
    /// It is older than all that are kept, or newer than the last one that was written.
    Extra,
    /// The last row has another hash than the one that was noted beside the table.
    Last,
}

impl fmt::Display for Break {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let what = match self.why {
            Why::Changed => "was changed, or does not follow from the one before",
            Why::Missing => "is missing",
            Why::Extra => "is not from bark",
            Why::Last => "is not the one that bark wrote last",
        };
        write!(f, "step {} {what}", self.position)
    }
}

/// What a row is about.
#[derive(Debug, Default)]
pub struct Subject {
    pub id: String,
    pub way: String,
    pub machine: String,
    pub from: String,
    pub to: String,
}

/// Which table a step is noted in.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Way {
    Sent,
    Received,
}

impl Store {
    /// Walks the whole chain. This changes nothing, and a broken chain is never repaired.
    pub async fn check(&self) -> Result<Checked, StoreError> {
        let ends = Ends::read(&self.connection).await?;
        let (mut position, mut hash) = (ends.cut, ends.cut_hash);
        let (mut steps, mut since, mut broken) = (0, None, None);
        let sql = format!("SELECT {COLUMNS} FROM history ORDER BY position");
        let mut rows = self.connection.query(sql, ()).await?;
        while let Some(row) = rows.next().await? {
            steps += 1;
            since = since.or(row.get(1).ok());
            if broken.is_some() {
                continue;
            }
            let (found, next): (i64, i64) = (row.get(0)?, position + 1);
            let fits = |entry: &Entry| {
                entry.digest == entry.digest() && entry.hash == link(&hash, &entry.digest)
            };
            broken = if found < next || ends.last < next {
                Some((found, Why::Extra))
            } else if found > next {
                Some((next, Why::Missing))
            } else if let Some(entry) = Entry::read(&row).filter(fits) {
                (position, hash) = (found, entry.hash);
                None
            } else {
                Some((found, Why::Changed))
            };
        }
        if broken.is_none() && position < ends.last {
            broken = Some((position + 1, Why::Missing));
        } else if broken.is_none() && (position, hash) != (ends.last, ends.last_hash) {
            broken = Some((position, Why::Last));
        }
        Ok(Checked {
            steps,
            since,
            broken: broken.map(|(position, why)| Break { position, why }),
        })
    }

    /// How many steps the history has, and when the oldest was, in milliseconds since 1970. It looks at
    /// no hash.
    pub async fn history_size(&self) -> Result<(usize, Option<i64>), StoreError> {
        let steps = "SELECT count(*) FROM history";
        let steps = size(count(&self.connection, steps, ()).await?);
        let oldest = "SELECT at FROM history ORDER BY position LIMIT 1";
        let since = first(self.connection.query(oldest, ()).await?).await?;
        Ok((steps, since))
    }

    /// For the tests.
    #[doc(hidden)]
    pub async fn history(&self) -> Result<Vec<Entry>, StoreError> {
        let sql = format!("SELECT {COLUMNS} FROM history ORDER BY position");
        let mut rows = self.connection.query(sql, ()).await?;
        let mut entries = Vec::new();
        while let Some(row) = rows.next().await? {
            entries.push(Entry::read(&row).ok_or_else(unreadable)?);
        }
        Ok(entries)
    }
}

impl Entry {
    /// `None` if somebody put something else in it.
    fn read(row: &Row) -> Option<Self> {
        let text = |column| row.get::<String>(column).ok();
        Some(Self {
            position: row.get(0).ok()?,
            at: row.get(1).ok()?,
            kind: text(2)?,
            reason: text(3)?,
            id: text(4)?,
            way: text(5)?,
            machine: text(6)?,
            from: text(7)?,
            to: text(8)?,
            digest: hash_in(row, 9)?,
            hash: hash_in(row, 10)?,
        })
    }

    /// Of the label and then every field with its length in front, as for the signature of a message.
    /// The form must stay as it is, or no row from before fits any more.
    fn digest(&self) -> Hash {
        let Self {
            position,
            at,
            kind,
            reason,
            id,
            way,
            machine,
            from,
            to,
            digest: _,
            hash: _,
        } = self;
        let mut hasher = blake3::Hasher::new();
        hasher.update(LABEL);
        let mut field = |value: &[u8]| {
            hasher.update(&(value.len() as u64).to_be_bytes());
            hasher.update(value);
        };
        field(&position.to_be_bytes());
        field(&at.to_be_bytes());
        for text in [kind, reason, id, way, machine, from, to] {
            field(text.as_bytes());
        }
        hasher.finalize().into()
    }
}

/// The hash of a row. Digests alone are enough to follow the chain.
fn link(before: &Hash, digest: &Hash) -> Hash {
    let mut hasher = blake3::Hasher::new();
    hasher.update(before);
    hasher.update(digest);
    hasher.finalize().into()
}

fn hash_in(row: &Row, column: usize) -> Option<Hash> {
    row.get::<Vec<u8>>(column).ok()?.try_into().ok()
}

/// The last row that was dropped and the last one that was written, noted beside the table: without
/// them nobody could tell whether rows are missing there.
#[derive(Default)]
struct Ends {
    cut: i64,
    cut_at: i64,
    cut_hash: Hash,
    last: i64,
    last_hash: Hash,
}

impl Ends {
    /// Whatever somebody made of it, messages must go on. A check sees that it does not fit.
    async fn read(connection: &Connection) -> Result<Self, StoreError> {
        let sql = "SELECT cut, cut_at, last, cut_hash, last_hash FROM history_ends";
        let mut rows = connection.query(sql, ()).await?;
        let Some(row) = rows.next().await? else {
            return Ok(Self::default());
        };
        let number = |column| row.get(column).unwrap_or_default();
        let position = |column| Some(number(column)).filter(|it| (0..TOO_MANY).contains(it));
        Ok(Self {
            cut: position(0).unwrap_or_default(),
            cut_at: number(1),
            last: position(2).unwrap_or_default(),
            cut_hash: hash_in(&row, 3).unwrap_or_default(),
            last_hash: hash_in(&row, 4).unwrap_or_default(),
        })
    }

    /// Also if somebody has deleted it.
    async fn write(&self, connection: &Connection) -> Result<(), StoreError> {
        let sql = "INSERT OR REPLACE INTO history_ends
            (one, cut, cut_at, cut_hash, last, last_hash) VALUES (1, ?1, ?2, ?3, ?4, ?5)";
        let row = (
            self.cut,
            self.cut_at,
            self.cut_hash.to_vec(),
            self.last,
            self.last_hash.to_vec(),
        );
        connection.execute(sql, row).await?;
        Ok(())
    }
}

/// Runs `sql`, which changes messages in the outbox or the inbox, and adds a row for each of them.
/// Returns how many it changed.
pub async fn change(
    connection: &Connection,
    now: i64,
    step: Step,
    way: Way,
    sql: &str,
    values: impl IntoParams,
) -> Result<usize, StoreError> {
    let (machine, here, name) = match way {
        Way::Sent => ("to_machine", "here", "sent"),
        Way::Received => ("from_machine", "0", "received"),
    };
    let sql = format!("{sql} RETURNING position, id, {machine}, from_session, to_session, {here}");
    let mut rows = connection.query(sql, values).await?;
    let mut changed: Vec<(i64, bool, Subject)> = Vec::new();
    while let Some(row) = rows.next().await? {
        let subject = Subject {
            id: row.get(1)?,
            way: name.into(),
            machine: row.get(2)?,
            from: row.get(3)?,
            to: row.get(4)?,
        };
        changed.push((row.get(0)?, row.get(5)?, subject));
    }
    changed.sort_by_key(|(position, ..)| *position);
    let number = changed.len();
    let ends = matches!(step, Step::Acked | Step::Expired | Step::Refused(_));
    let mut subjects = Vec::new();
    for (_, here, subject) in changed {
        // One between two sessions here ends in the mailbox, if it came that far.
        if ends && here {
            let sql = "SELECT count(*) FROM inbox WHERE from_machine = ?1 AND id = ?2";
            let row = (subject.machine.as_str(), subject.id.as_str());
            if count(connection, sql, row).await? > 0 {
                continue;
            }
        }
        subjects.push(subject);
    }
    let (kind, reason) = match step {
        Step::Queued => ("queued", None),
        Step::HeldBack(reason) => ("held_back", Some(reason.into())),
        Step::Delivered => ("delivered", None),
        Step::Arrived => ("arrived", None),
        Step::Listed => ("listed", None),
        Step::Acked => ("acked", None),
        Step::Expired => ("expired", None),
        Step::Refused(reason) => ("refused", reason),
    };
    let reason = reason.map(word).unwrap_or_default();
    add(connection, now, kind, &reason, subjects).await?;
    Ok(number)
}

/// The only way into the history. It must be in the same transaction as the step itself. It never
/// refuses because the chain is broken.
pub async fn add(
    connection: &Connection,
    now: i64,
    kind: &str,
    reason: &str,
    subjects: Vec<Subject>,
) -> Result<(), StoreError> {
    if subjects.is_empty() {
        return Ok(());
    }
    let mut ends = Ends::read(connection).await?;
    // The same as `last`, unless somebody changed something.
    // Not `max(position)`, which would read the whole table each time.
    let newest = "SELECT position FROM history WHERE position < ?1 ORDER BY position DESC LIMIT 1";
    let newest = connection.query(newest, (TOO_MANY,)).await?;
    let newest = first(newest).await?.unwrap_or_default();
    let (mut position, mut hash) = (ends.last.max(ends.cut).max(newest), ends.last_hash);
    for subject in subjects {
        position += 1;
        let mut entry = Entry {
            position,
            at: now,
            kind: kind.into(),
            reason: reason.into(),
            id: subject.id,
            way: subject.way,
            machine: subject.machine,
            from: subject.from,
            to: subject.to,
            digest: Hash::default(),
            hash: Hash::default(),
        };
        entry.digest = entry.digest();
        hash = link(&hash, &entry.digest);
        let sql = format!(
            "INSERT INTO history ({COLUMNS})
            VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)"
        );
        let row = (
            entry.position,
            entry.at,
            entry.kind,
            entry.reason,
            entry.id,
            entry.way,
            entry.machine,
            entry.from,
            entry.to,
            entry.digest.to_vec(),
            hash.to_vec(),
        );
        connection.execute(sql, row).await?;
    }
    (ends.last, ends.last_hash) = (position, hash);
    ends.write(connection).await
}

/// Drops the oldest rows, up to the last one from `old` or before. A row whose time cannot be right,
/// because the clock was wrong, goes together with a later one: nobody knows how old it is.
pub async fn cut(connection: &Connection, now: i64, old: i64) -> Result<(), StoreError> {
    let mut ends = Ends::read(connection).await?;
    let mut latest = Some(ends.cut_at).filter(|at| *at <= now).unwrap_or(0);
    let mut cut = None;
    let sql = "SELECT position, at, hash FROM history WHERE position < ?1 ORDER BY position";
    let mut rows = connection.query(sql, (TOO_MANY,)).await?;
    while let Some(row) = rows.next().await? {
        let at: i64 = row.get(1).unwrap_or(i64::MAX);
        if at > now || at < latest {
            continue;
        }
        if at > old {
            break;
        }
        latest = at;
        cut = Some((row.get::<i64>(0)?, hash_in(&row, 2).unwrap_or_default()));
    }
    drop(rows);
    let Some((position, hash)) = cut else {
        return Ok(());
    };
    let sql = "DELETE FROM history WHERE position <= ?1 OR position >= ?2 AND at <= ?3";
    connection.execute(sql, (position, TOO_MANY, old)).await?;
    (ends.cut, ends.cut_at, ends.cut_hash) = (position, latest, hash);
    ends.write(connection).await
}
