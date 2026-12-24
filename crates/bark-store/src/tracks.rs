//! Where messages are and what happened to them, for the user. Nothing here holds what a message
//! says, and looking changes nothing.

use bark_proto::{End, MachineKey, MessageId, Refusal, SessionName};
use serde::{Deserialize, Serialize};
use turso::Row;

use crate::mailbox::State;
use crate::names::resolve;
use crate::values::{from_word, parsed, size, word};
use crate::{Reason, Sent, Store, StoreError};

/// What happened to a message, as far as this machine knows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Track {
    pub id: MessageId,
    pub from: SessionName,
    pub from_machine: MachineKey,
    pub to: SessionName,
    pub to_machine: MachineKey,
    /// The length of its text.
    pub bytes: usize,
    /// With the time of each, in milliseconds since 1970 by this machine's clock.
    pub steps: Vec<(i64, Step)>,
    /// Why the message before it was not taken. This one waits for that, which keeps their order.
    pub behind: Option<Refusal>,
    /// The mailbox here that it is from. `None` for another machine's, and from an older node.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from_mailbox: Option<i64>,
    /// The mailbox here that it is in, or would get to now. `None` for another machine's, if there
    /// is none, and from an older node.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to_mailbox: Option<i64>,
    /// The message that it answers. `None` also from an older node, and for an older message.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub in_reply_to: Option<MessageId>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Step {
    /// A session here sent it.
    Queued,
    /// Its machine did not take it, and is asked again. Only the last time is known.
    HeldBack(Refusal),
    /// Its machine has it on disk.
    Delivered,
    /// It came from another machine.
    Arrived,
    /// Its session got it for the first time.
    Listed,
    Acked,
    Expired,
    Refused(Option<Reason>),
}

/// What has not ended.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Unended {
    /// All mailboxes, by name.
    pub mailboxes: Vec<Load>,
    pub queues: Vec<Queue>,
}

/// How much is in a mailbox.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Load {
    pub name: SessionName,
    pub unread: usize,
    /// For an acknowledgement, also the unread ones.
    pub waiting: usize,
    /// Stays the same when the name changes, and is never used again. `None` from an older node.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mailbox: Option<i64>,
    /// Of its last session, which only said so. `None` also from an older node.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conversation: Option<String>,
}

/// The messages that a session has not got yet.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Queue {
    pub to: SessionName,
    pub to_machine: MachineKey,
    pub messages: usize,
    /// When the oldest was sent, in milliseconds since 1970.
    pub since: i64,
    /// Why one of them was not taken, if that was only for now.
    pub held_back: Option<Refusal>,
}

impl Store {
    /// The newest messages, at most `at_most`, or the ones with this id. The oldest of them is first.
    /// `own` is this machine.
    pub async fn tracks(
        &self,
        own: &MachineKey,
        id: Option<MessageId>,
        at_most: usize,
    ) -> Result<Vec<Track>, StoreError> {
        let values = (
            own.to_string(),
            id.map(|id| id.to_string()),
            i64::try_from(at_most).unwrap_or(i64::MAX),
        );
        let now = self.now();
        let held = self.held(now).await?;
        let mut tracks = Vec::new();
        // A message between two sessions here is in both tables.
        let sql = "SELECT o.id, o.from_session, ?1, o.to_session, o.to_machine, o.bytes,
                o.state, o.ended_at, i.state, i.ended_at, i.listed_at,
                o.queued_at, o.held_at, o.held_for, o.delivered_at, o.reason,
                o.expires_at, i.expires_at, o.from_mailbox, i.mailbox, o.in_reply_to
            FROM outbox o LEFT JOIN inbox i
                ON i.from_machine = ?1 AND i.id = o.id
            WHERE ?2 IS NULL OR o.id = ?2
            ORDER BY o.position DESC LIMIT ?3";
        let mut rows = self.connection.query(sql, values.clone()).await?;
        while let Some(row) = rows.next().await? {
            let mut track = sent_track(&row, now, &held)?;
            let has_ended = matches!(
                track.steps.last(),
                Some((_, Step::Acked | Step::Expired | Step::Refused(_)))
            );
            if track.to_mailbox.is_none() && track.to_machine == *own && !has_ended {
                track.to_mailbox = resolve(&self.connection, now, &track.to).await?;
            }
            tracks.push(track);
        }
        let sql = "SELECT id, from_session, from_machine, to_session, ?1, bytes,
                state, ended_at, listed_at, arrived_at, expires_at, mailbox, in_reply_to
            FROM inbox
            WHERE from_machine <> ?1 AND (?2 IS NULL OR id = ?2)
            ORDER BY position DESC LIMIT ?3";
        let mut rows = self.connection.query(sql, values).await?;
        while let Some(row) = rows.next().await? {
            let mut steps = vec![(row.get(9)?, Step::Arrived)];
            steps.extend(listed(&row, 8)?);
            steps.extend(end(&row, [6, 7, 10], now, None)?);
            tracks.push(Track {
                to_mailbox: row.get(11)?,
                in_reply_to: answered(&row, 12)?,
                ..track(&row, steps)?
            });
        }
        // Sorting leaves those of one moment as they are, and up to here the newest is first.
        tracks.reverse();
        tracks.sort_by_key(|track| track.steps.first().map(|(time, _)| *time));
        let extra = tracks.len().saturating_sub(at_most);
        Ok(tracks.split_off(extra))
    }

    /// The queues in which a message was not taken for now, and why.
    async fn held(&self, now: i64) -> Result<Vec<(Line, Refusal)>, StoreError> {
        let sql = "SELECT from_mailbox, to_machine, to_session, held_for FROM outbox
            WHERE state = ?1 AND expires_at > ?2 AND held_for IS NOT NULL";
        let values = (word(Sent::Queued), now);
        let mut rows = self.connection.query(sql, values).await?;
        let mut held = Vec::new();
        while let Some(row) = rows.next().await? {
            let line = (row.get(0)?, row.get(1)?, row.get(2)?);
            held.push((line, from_word(row.get(3)?)?));
        }
        Ok(held)
    }

    /// How much waits, and where. `own` is this machine.
    pub async fn unended(&self, own: &MachineKey) -> Result<Unended, StoreError> {
        let now = self.now();
        let sql = "SELECT m.name, count(i.id), coalesce(sum(i.seen), 0), m.position,
                m.conversation
            FROM mailboxes m LEFT JOIN inbox i
                ON i.mailbox = m.position AND i.state = ?1 AND i.expires_at > ?2
            GROUP BY m.name, m.position, m.conversation ORDER BY m.name";
        let values = (word(State::Waiting), now);
        let mut rows = self.connection.query(sql, values).await?;
        let mut mailboxes = Vec::new();
        while let Some(row) = rows.next().await? {
            let (waiting, seen): (i64, i64) = (row.get(1)?, row.get(2)?);
            mailboxes.push(Load {
                name: parsed(row.get(0)?)?,
                unread: size(waiting - seen),
                waiting: size(waiting),
                mailbox: Some(row.get(3)?),
                conversation: row.get(4)?,
            });
        }
        let sql = "SELECT to_session, to_machine, count(*), min(queued_at), max(held_for)
            FROM outbox WHERE state = ?1 AND expires_at > ?2
            GROUP BY to_machine, to_session ORDER BY min(queued_at)";
        let values = (word(Sent::Queued), now);
        let mut rows = self.connection.query(sql, values).await?;
        let mut queues: Vec<Queue> = Vec::new();
        while let Some(row) = rows.next().await? {
            let held_back: Option<String> = row.get(4)?;
            let mut queue = Queue {
                to: parsed(row.get(0)?)?,
                to_machine: parsed(row.get(1)?)?,
                messages: size(row.get(2)?),
                since: row.get(3)?,
                held_back: held_back.map(from_word).transpose()?,
            };
            if queue.to_machine == *own
                && let Some(name) = self.current_name(now, &queue.to).await?
            {
                queue.to = name;
            }
            let same =
                |other: &&mut Queue| (&other.to, other.to_machine) == (&queue.to, queue.to_machine);
            match queues.iter_mut().find(same) {
                // That one has the oldest message, because of the order.
                Some(other) => {
                    other.messages += queue.messages;
                    other.held_back = other.held_back.or(queue.held_back);
                }
                None => queues.push(queue),
            }
        }
        Ok(Unended { mailboxes, queues })
    }
}

/// One sender's messages for one mailbox: its place here, the machine and the name.
type Line = (Option<i64>, String, String);

fn sent_track(row: &Row, now: i64, held: &[(Line, Refusal)]) -> Result<Track, StoreError> {
    let mut steps = vec![(row.get(11)?, Step::Queued)];
    let (held_at, held_for): (Option<i64>, Option<String>) = (row.get(12)?, row.get(13)?);
    if let (Some(at), Some(reason)) = (held_at, held_for) {
        steps.push((at, Step::HeldBack(from_word(reason)?)));
    }
    let delivered: Option<i64> = row.get(14)?;
    steps.extend(delivered.map(|at| (at, Step::Delivered)));
    steps.extend(listed(row, 10)?);
    // It ends in the mailbox, and the sender hears of it later.
    let reason: Option<String> = row.get(15)?;
    let ended = match end(row, [8, 9, 17], now, None)? {
        None => end(row, [6, 7, 16], now, reason)?,
        ended => ended,
    };
    steps.extend(ended);
    let line: Line = (row.get(18)?, row.get(4)?, row.get(3)?);
    let behind = match steps.as_slice() {
        [(_, Step::Queued)] => held.iter().find(|(other, _)| *other == line),
        _ => None,
    };
    Ok(Track {
        behind: behind.map(|(_, reason)| *reason),
        from_mailbox: row.get(18)?,
        to_mailbox: row.get(19)?,
        in_reply_to: answered(row, 20)?,
        ..track(row, steps)?
    })
}

/// From a row whose first columns say which message it is.
fn track(row: &Row, steps: Vec<(i64, Step)>) -> Result<Track, StoreError> {
    Ok(Track {
        id: parsed(row.get(0)?)?,
        from: parsed(row.get(1)?)?,
        from_machine: parsed(row.get(2)?)?,
        to: parsed(row.get(3)?)?,
        to_machine: parsed(row.get(4)?)?,
        bytes: size(row.get(5)?),
        steps,
        behind: None,
        from_mailbox: None,
        to_mailbox: None,
        in_reply_to: None,
    })
}

fn answered(row: &Row, column: usize) -> Result<Option<MessageId>, StoreError> {
    let id: Option<String> = row.get(column)?;
    id.map(parsed).transpose()
}

fn listed(row: &Row, column: usize) -> Result<Option<(i64, Step)>, StoreError> {
    let at: Option<i64> = row.get(column)?;
    Ok(at.map(|at| (at, Step::Listed)))
}

/// From the columns with the state, the time of the end and when it runs out. The node notes that a
/// message has run out only later.
fn end(
    row: &Row,
    [state, ended_at, expires_at]: [usize; 3],
    now: i64,
    reason: Option<String>,
) -> Result<Option<(i64, Step)>, StoreError> {
    // None of them is there if the message is not in that table.
    let (Some(state), Some(expires_at)): (Option<String>, Option<i64>) =
        (row.get(state)?, row.get(expires_at)?)
    else {
        return Ok(None);
    };
    let Some(at) = row.get::<Option<i64>>(ended_at)? else {
        let waits = state == word(State::Waiting) || state == word(Sent::Queued);
        return Ok((waits && expires_at <= now).then_some((expires_at, Step::Expired)));
    };
    let step = match from_word(state)? {
        End::Acked => Step::Acked,
        // Earlier, if its mailbox was given up.
        End::Expired => return Ok(Some((at.min(expires_at), Step::Expired))),
        End::Refused => Step::Refused(reason.map(from_word).transpose()?),
    };
    Ok(Some((at, step)))
}
