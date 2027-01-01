use std::time::Duration;

use bark_proto::{
    Acked, EXPIRY_MAX, End, MachineKey, Message, MessageId, Page, PairingNews, Refusal,
    SessionName, Step, Verified, Waiting,
};
use serde::Serialize;
use turso::Connection;

use crate::closing::open;
use crate::files;
use crate::history::{Way, change};
use crate::machines::unheard;
use crate::names::{named, recipient};
use crate::outbox::{NOTICE_LISTED, NOTICE_NEW, NOTICES};
use crate::store::whole;
use crate::values::{
    count, first, from_json, from_word, length, milliseconds, parsed, read_messages, to_json,
    unreadable, word,
};
use crate::{Store, StoreError};

/// Whether a session was woken for a message. One that wakes nobody is not announced by itself, but it
/// counts when another one wakes the session, because `inbox` lists both.
const NEW: i64 = 0;
const ANNOUNCED: i64 = 1;
const QUIET: i64 = 2;
const QUIET_ANNOUNCED: i64 = 3;

/// Which messages a session is being told about.
#[derive(Debug, Default)]
pub struct Told {
    positions: Vec<i64>,
    /// Of those that are to wake.
    newest: Option<i64>,
}

impl Told {
    /// The position of the newest message among them that is to wake. `None` if there is nothing to tell.
    pub fn newest(&self) -> Option<i64> {
        self.newest
    }
}

/// How much this machine takes. The node's configuration sets it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// The longest text, in bytes.
    pub message_bytes: usize,
    /// The most messages that wait in one mailbox.
    pub mailbox_messages: u32,
}

/// What to answer the machine that delivered a message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Received {
    /// The message is on disk, from now or from before.
    Accepted,
    Refused(Refusal),
}

/// A message that a mailbox listed, to pass on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Held {
    Waits(Box<Message>),
    /// Its text is deleted.
    Ended,
    /// Never listed there.
    Nowhere,
    /// Machines may use one id each: which one is meant cannot be known.
    Several,
}

/// Which part of a mailbox to list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Part {
    /// Only what came after this position. 0 is the start.
    pub after: i64,
    pub at_most: usize,
    /// How much text, in bytes. The first message is listed even if it is longer.
    pub bytes: usize,
}

impl Part {
    pub const ALL: Self = Self {
        after: 0,
        at_most: usize::MAX,
        bytes: usize::MAX,
    };
}

/// What a mailbox has to be reminded of.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Unread {
    /// Who wrote what it has not listed yet, one entry for each message.
    pub from: Vec<Sender>,
    /// How many of its own messages ended without a notice being shown.
    pub notices: usize,
    /// How many messages and notices it has listed, but not acknowledged.
    pub listed: usize,
    /// What became of pairings that it has not been told about.
    pub pairings: Vec<PairingNews>,
}

/// Who a message is from. The session name is only what that machine says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sender {
    pub machine: MachineKey,
    pub session: SessionName,
}

impl Sender {
    fn of(message: Message) -> Self {
        Self {
            machine: message.from_machine,
            session: message.from,
        }
    }
}

/// Tells the sender's machine how a message ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Receipt {
    pub id: MessageId,
    pub end: End,
}

/// How far a message that was received has come.
#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    Waiting,
    Acked,
    Expired,
}

/// The mailboxes. A message keeps its row after it has ended, without its text, so that a late
/// repeat of it is known. Ids count per sending machine: one machine cannot use up another's.
impl Store {
    /// What a reply from `by` to machine `to` did to the message it answers, for one that is asked
    /// again. It changes nothing.
    pub async fn answered(
        &self,
        by: &SessionName,
        id: MessageId,
        to: &MachineKey,
    ) -> Result<Acked, StoreError> {
        let answers = answers(&self.connection, by, to, id).await?;
        Ok(match answers.is_empty() {
            true => Acked::Unknown,
            false => Acked::Before,
        })
    }

    /// Takes a message that machine `by` hands over to this one, `own`. `by` is what the link proved,
    /// and is `own` for a message from here.
    pub async fn receive(
        &mut self,
        own: &MachineKey,
        by: &MachineKey,
        message: &Verified,
        expires_in: Duration,
        limits: &Limits,
    ) -> Result<Received, StoreError> {
        let now = self.now();
        let ended = &mut self.ended;
        whole(&mut self.connection, async |step| {
            *ended |= expire_received(step, now).await?;
            take(step, now, [own, by], message, expires_in, limits).await
        })
        .await
    }

    /// What [`Store::receive`] would answer now without keeping the message, or None if it would keep it. For one whose
    /// files have to come first. It changes nothing.
    pub async fn would_answer(
        &self,
        own: &MachineKey,
        by: &MachineKey,
        message: &Verified,
        limits: &Limits,
    ) -> Result<Option<Received>, StoreError> {
        let looked = look(&self.connection, self.now(), [own, by], message, limits).await?;
        Ok(looked.err())
    }

    /// The messages that wait in a mailbox, oldest first. The only thing this changes is that the
    /// listed ones count as seen from now on.
    pub async fn mailbox(&mut self, of: &SessionName, part: Part) -> Result<Page, StoreError> {
        let (now, of) = (self.now(), of.to_string());
        let ended = &mut self.ended;
        whole(&mut self.connection, async |step| {
            *ended |= expire_received(step, now).await?;
            let sql = "SELECT position, message, seen FROM inbox
                WHERE mailbox = (SELECT position FROM mailboxes WHERE name = ?1)
                AND ended_at IS NULL AND position > ?2 ORDER BY position";
            let row = (of.as_str(), part.after);
            let mut rows = step.query(sql, row).await?;
            let (mut messages, mut bytes) = (Vec::<Waiting>::new(), 0_usize);
            while messages.len() < part.at_most
                && let Some(row) = rows.next().await?
            {
                let message = from_json(row.get(1)?)?;
                bytes = bytes.saturating_add(message.bytes());
                bytes = bytes.saturating_add(files::listed(&message));
                if bytes > part.bytes && !messages.is_empty() {
                    break;
                }
                messages.push(Waiting {
                    position: row.get(0)?,
                    message,
                    seen: row.get(2)?,
                    given: false,
                });
            }
            drop(rows);
            let last = messages.last().map_or(part.after, |last| last.position);
            if messages.iter().any(|it| !it.seen) {
                let sql = "UPDATE inbox SET seen = 1, announced = 1, listed_at = ?4
                    WHERE mailbox = (SELECT position FROM mailboxes WHERE name = ?1)
                    AND ended_at IS NULL AND seen = 0 AND position > ?2 AND position <= ?3";
                let row = (of.as_str(), part.after, last, now);
                change(step, now, Step::Listed, Way::Received, sql, row).await?;
            }
            let sql = "SELECT count(*) FROM inbox
                WHERE mailbox = (SELECT position FROM mailboxes WHERE name = ?1)
                AND ended_at IS NULL AND position > ?2";
            let more = count(step, sql, (of.as_str(), last)).await?;
            let more = usize::try_from(more).unwrap_or(0);
            Ok(Page { messages, more })
        })
        .await
    }

    /// The messages with this id that wait in a mailbox. Machines may have sent it the same one, but hardly ever do. The only
    /// thing that this changes is that they count as seen. None if they have all ended, and `None` if there never was one.
    pub async fn with_id(
        &mut self,
        of: &SessionName,
        id: MessageId,
    ) -> Result<Option<Vec<Waiting>>, StoreError> {
        let (now, of, id) = (self.now(), of.to_string(), id.to_string());
        let ended = &mut self.ended;
        whole(&mut self.connection, async |step| {
            *ended |= expire_received(step, now).await?;
            let sql = "SELECT position, message, seen FROM inbox
                WHERE mailbox = (SELECT position FROM mailboxes WHERE name = ?1)
                AND id = ?2 ORDER BY position";
            let mut rows = step.query(sql, (of.as_str(), id.as_str())).await?;
            let mut waiting = None;
            while let Some(row) = rows.next().await? {
                let waiting = waiting.get_or_insert_with(Vec::new);
                // The text of one that has ended is deleted.
                if let Some(json) = row.get::<Option<String>>(1)? {
                    waiting.push(Waiting {
                        position: row.get(0)?,
                        message: from_json(json)?,
                        seen: row.get(2)?,
                        given: false,
                    });
                }
            }
            drop(rows);
            if waiting.iter().flatten().any(|it| !it.seen) {
                let sql = "UPDATE inbox SET seen = 1, announced = 1, listed_at = ?3
                    WHERE mailbox = (SELECT position FROM mailboxes WHERE name = ?1)
                    AND ended_at IS NULL AND seen = 0 AND id = ?2";
                let row = (of.as_str(), id.as_str(), now);
                change(step, now, Step::Listed, Way::Received, sql, row).await?;
            }
            Ok(waiting)
        })
        .await
    }

    /// This changes nothing.
    pub async fn unread(&self, of: &SessionName) -> Result<Unread, StoreError> {
        let sql = "SELECT message FROM inbox
            WHERE mailbox = (SELECT position FROM mailboxes WHERE name = ?1)
            AND ended_at IS NULL AND seen = 0 AND expires_at > ?2 ORDER BY position";
        let row = (of.to_string(), self.now());
        let new = read_messages(self.connection.query(sql, row).await?).await?;
        let sql = "SELECT count(*) FROM inbox
            WHERE mailbox = (SELECT position FROM mailboxes WHERE name = ?1)
            AND ended_at IS NULL AND seen = 1 AND expires_at > ?2";
        let row = (of.to_string(), self.now());
        let listed = count(&self.connection, sql, row).await?;
        let sql = format!(
            "SELECT count(*) FROM outbox
            WHERE from_mailbox = (SELECT position FROM mailboxes WHERE name = ?1)
            AND {NOTICES} AND notice = ?2"
        );
        let notices =
            async |shown: i64| count(&self.connection, &sql, (of.to_string(), shown)).await;
        let listed = listed + notices(NOTICE_LISTED).await?;
        Ok(Unread {
            from: new.into_iter().map(Sender::of).collect(),
            notices: usize::try_from(notices(NOTICE_NEW).await?).unwrap_or(0),
            listed: usize::try_from(listed).unwrap_or(0),
            pairings: unheard(&self.connection, &of.to_string())
                .await?
                .into_iter()
                .map(|(_, news)| news)
                .collect(),
        })
    }

    /// Which machines sent the messages with this id that a mailbox has listed. Ids are unique only
    /// per machine. One that was never listed is left out, so nobody can have it ended unread by
    /// sending another one with its id.
    pub async fn authors(
        &self,
        of: &SessionName,
        id: MessageId,
    ) -> Result<Vec<MachineKey>, StoreError> {
        authors(&self.connection, of, id).await
    }

    /// A message with this id that a mailbox has listed, as its author wrote it. One that was never
    /// listed is left out, as for [`Store::authors`].
    pub async fn to_pass_on(
        &mut self,
        of: &SessionName,
        id: MessageId,
    ) -> Result<Held, StoreError> {
        let (now, of, id) = (self.now(), of.to_string(), id.to_string());
        let ended = &mut self.ended;
        whole(&mut self.connection, async |step| {
            *ended |= expire_received(step, now).await?;
            let sql = "SELECT message FROM inbox
                WHERE mailbox = (SELECT position FROM mailboxes WHERE name = ?1)
                AND id = ?2 AND seen = 1 ORDER BY position";
            let mut rows = step.query(sql, (of.as_str(), id.as_str())).await?;
            let mut waiting = Vec::new();
            let mut any = false;
            while let Some(row) = rows.next().await? {
                any = true;
                if let Some(json) = row.get::<Option<String>>(0)? {
                    waiting.push(from_json(json)?);
                }
            }
            Ok(match (waiting.len(), any) {
                (0, false) => Held::Nowhere,
                (0, true) => Held::Ended,
                (1, _) => Held::Waits(Box::new(waiting.remove(0))),
                _ => Held::Several,
            })
        })
        .await
    }

    /// How deep a message is that a mailbox got, also one that has ended. `None` if there is none.
    pub async fn depth(
        &self,
        of: &SessionName,
        from: &MachineKey,
        id: MessageId,
    ) -> Result<Option<u32>, StoreError> {
        let sql = "SELECT depth FROM inbox
            WHERE mailbox = (SELECT position FROM mailboxes WHERE name = ?1)
            AND from_machine = ?2 AND id = ?3";
        let row = (of.to_string(), from.to_string(), id.to_string());
        let depth = first(self.connection.query(sql, row).await?).await?;
        depth
            .map(|depth| u32::try_from(depth).map_err(|_| unreadable()))
            .transpose()
    }

    /// Who wrote what nobody has told the session yet, to wake it with, and which messages those are. Nobody, as long
    /// as all of it is quiet. They count as told only with `heard`.
    pub async fn news(&mut self, to: &SessionName) -> Result<(Vec<Sender>, Told), StoreError> {
        // If that fails again, they are left out below.
        let _ = self.mark_heard().await;
        let now = self.now();
        let (ended, unmarked) = (&mut self.ended, &self.unmarked);
        whole(&mut self.connection, async |step| {
            *ended |= expire_received(step, now).await?;
            news(step, to, unmarked).await
        })
        .await
    }

    /// The session has heard of these, so each counts once. The wake-up may get lost, so it does not count as seen.
    /// Not of all that is there now: more may have come meanwhile, or gone into its mailbox from another one. After an
    /// error they count all the same, as long as this store is open, and it writes that down when it can.
    pub async fn heard(&mut self, told: &Told) -> Result<(), StoreError> {
        self.unmarked.extend(&told.positions);
        self.mark_heard().await
    }

    pub(crate) async fn mark_heard(&mut self) -> Result<(), StoreError> {
        if self.unmarked.is_empty() {
            return Ok(());
        }
        let unmarked = &self.unmarked;
        whole(&mut self.connection, async |step| {
            mark(step, unmarked).await
        })
        .await?;
        self.unmarked.clear();
        Ok(())
    }

    /// Both at once, for a session that cannot say what it has heard.
    pub async fn announce(&mut self, to: &SessionName) -> Result<Vec<Sender>, StoreError> {
        self.mark_heard().await?;
        let now = self.now();
        let ended = &mut self.ended;
        whole(&mut self.connection, async |step| {
            *ended |= expire_received(step, now).await?;
            let (from, told) = news(step, to, &[]).await?;
            mark(step, &told.positions).await?;
            Ok(from)
        })
        .await
    }

    /// Nobody heard the last announcement, so the next one is about everything that is still unseen.
    pub async fn unheard(&mut self, to: &SessionName) -> Result<(), StoreError> {
        let sql = "UPDATE inbox SET announced = CASE announced WHEN ?2 THEN ?4 ELSE ?5 END
            WHERE mailbox = (SELECT position FROM mailboxes WHERE name = ?1)
            AND ended_at IS NULL AND announced IN (?2, ?3) AND seen = 0";
        let row = (to.to_string(), ANNOUNCED, QUIET_ANNOUNCED, NEW, QUIET);
        self.connection.execute(sql, row).await?;
        Ok(())
    }

    /// Ends a message in the mailbox `by`, and deletes its text.
    pub async fn ack(
        &mut self,
        by: &SessionName,
        from: &MachineKey,
        id: MessageId,
    ) -> Result<Acked, StoreError> {
        let now = self.now();
        whole(&mut self.connection, async |step| {
            acknowledge(step, now, by, from, id).await
        })
        .await
    }

    /// How the messages from a machine ended, oldest message first, at most `at_most`. Each one is
    /// offered until that machine has confirmed it.
    pub async fn receipts(
        &self,
        to: &MachineKey,
        at_most: u32,
    ) -> Result<Vec<Receipt>, StoreError> {
        receipts(&self.connection, to, at_most).await
    }

    /// Machine `by` has the receipt on disk.
    pub async fn confirmed(&mut self, by: &MachineKey, id: MessageId) -> Result<(), StoreError> {
        confirmed(&self.connection, by, id).await
    }
}

/// The question of [`Store::authors`].
pub async fn authors(
    connection: &Connection,
    of: &SessionName,
    id: MessageId,
) -> Result<Vec<MachineKey>, StoreError> {
    let sql = "SELECT from_machine FROM inbox
        WHERE mailbox = (SELECT position FROM mailboxes WHERE name = ?1)
        AND id = ?2 AND seen = 1 ORDER BY position";
    let mut rows = connection
        .query(sql, (of.to_string(), id.to_string()))
        .await?;
    let mut authors = Vec::new();
    while let Some(row) = rows.next().await? {
        authors.push(parsed(row.get(0)?)?);
    }
    Ok(authors)
}

/// The question of [`Store::receipts`].
pub async fn receipts(
    connection: &Connection,
    to: &MachineKey,
    at_most: u32,
) -> Result<Vec<Receipt>, StoreError> {
    let sql = "SELECT id, state FROM inbox
        WHERE from_machine = ?1 AND ended_at IS NOT NULL AND confirmed = 0
        ORDER BY position LIMIT ?2";
    let values = (to.to_string(), i64::from(at_most));
    let mut rows = connection.query(sql, values).await?;
    let mut receipts = Vec::new();
    while let Some(row) = rows.next().await? {
        receipts.push(Receipt {
            id: parsed(row.get(0)?)?,
            end: from_word(row.get(1)?)?,
        });
    }
    Ok(receipts)
}

/// The step of [`Store::confirmed`].
pub async fn confirmed(
    connection: &Connection,
    by: &MachineKey,
    id: MessageId,
) -> Result<(), StoreError> {
    let sql = "UPDATE inbox SET confirmed = 1
        WHERE from_machine = ?1 AND id = ?2 AND ended_at IS NOT NULL";
    let row = (by.to_string(), id.to_string());
    connection.execute(sql, row).await?;
    Ok(())
}

/// Ends what waited too long. Everything that looks at a mailbox starts with this. Whether it ended
/// any.
pub async fn expire_received(connection: &Connection, now: i64) -> Result<bool, StoreError> {
    let sql = "SELECT count(*) FROM inbox WHERE ended_at IS NULL AND expires_at <= ?1";
    if count(connection, sql, (now,)).await? == 0 {
        return Ok(false);
    }
    let sql = "UPDATE inbox SET state = ?2, ended_at = ?1, message = NULL
        WHERE ended_at IS NULL AND expires_at <= ?1";
    let row = (now, word(State::Expired));
    Ok(change(connection, now, Step::Expired, Way::Received, sql, row).await? > 0)
}

/// Ends the mailboxes that had no session since `old`, with their messages and old names. How their own
/// messages end is then told to nobody.
pub async fn abandon(connection: &Connection, now: i64, old: i64) -> Result<(), StoreError> {
    let sql = "UPDATE inbox SET state = ?3, ended_at = ?2, message = NULL
        WHERE state = ?1 AND mailbox IN (SELECT position FROM mailboxes WHERE used_at <= ?4)";
    let row = (word(State::Waiting), now, word(State::Expired), old);
    change(connection, now, Step::Expired, Way::Received, sql, row).await?;
    let sql = "DELETE FROM forwards WHERE until <= ?1
        OR mailbox IN (SELECT position FROM mailboxes WHERE used_at <= ?2)";
    connection.execute(sql, (now, old)).await?;
    for sql in [
        "DELETE FROM owners WHERE mailbox IN (SELECT position FROM mailboxes WHERE used_at <= ?1
            UNION ALL SELECT position FROM closed WHERE used_at <= ?1)",
        "DELETE FROM mailboxes WHERE used_at <= ?1",
        "DELETE FROM closed WHERE used_at <= ?1",
    ] {
        connection.execute(sql, (old,)).await?;
    }
    Ok(())
}

pub async fn acknowledge(
    connection: &Connection,
    now: i64,
    by: &SessionName,
    from: &MachineKey,
    id: MessageId,
) -> Result<Acked, StoreError> {
    expire_received(connection, now).await?;
    let Some(mailbox) = named(connection, by).await? else {
        return Ok(Acked::Unknown);
    };
    let key = (from.to_string(), id.to_string(), mailbox);
    let sql = "SELECT count(*) FROM inbox WHERE from_machine = ?1 AND id = ?2 AND mailbox = ?3";
    if count(connection, sql, key.clone()).await? == 0 {
        return Ok(Acked::Unknown);
    }
    let sql = "UPDATE inbox SET state = ?3, ended_at = ?4, message = NULL
        WHERE from_machine = ?1 AND id = ?2 AND state = ?5";
    let row = (key.0, key.1, word(State::Acked), now, word(State::Waiting));
    match change(connection, now, Step::Acked, Way::Received, sql, row).await? {
        0 => Ok(Acked::Before),
        _ => Ok(Acked::Now),
    }
}

/// What a reply from mailbox `by` to machine `to` does to the message it answers. It ends what the
/// session has listed with that id, whoever wrote it. When two machines used the id, it ends only the
/// one from `to`: otherwise a machine that learnt an id could end another's message.
pub async fn answer(
    connection: &Connection,
    now: i64,
    by: &SessionName,
    to: &MachineKey,
    id: MessageId,
) -> Result<Acked, StoreError> {
    let mut answered = Acked::Unknown;
    for from in answers(connection, by, to, id).await? {
        answered = most(answered, acknowledge(connection, now, by, &from, id).await?);
    }
    Ok(answered)
}

/// What both did together.
pub fn most(one: Acked, other: Acked) -> Acked {
    match (one, other) {
        (Acked::Now, _) | (_, Acked::Now) => Acked::Now,
        (Acked::Before, _) | (_, Acked::Before) => Acked::Before,
        _ => Acked::Unknown,
    }
}

/// Who wrote the messages that such a reply ends.
async fn answers(
    connection: &Connection,
    by: &SessionName,
    to: &MachineKey,
    id: MessageId,
) -> Result<Vec<MachineKey>, StoreError> {
    let mut authors = authors(connection, by, id).await?;
    if authors.len() > 1 {
        authors.retain(|author| author == to);
    }
    Ok(authors)
}

/// Without those that are `heard`.
async fn news(
    connection: &Connection,
    to: &SessionName,
    heard: &[i64],
) -> Result<(Vec<Sender>, Told), StoreError> {
    let nothing = || (Vec::new(), Told::default());
    let name = to.to_string();
    // Mostly there is none, and then no message is read.
    let sql = "SELECT count(*) FROM inbox
        WHERE mailbox = (SELECT position FROM mailboxes WHERE name = ?1)
        AND ended_at IS NULL AND announced = ?2";
    if count(connection, sql, (name.clone(), NEW)).await? == 0 {
        return Ok(nothing());
    }
    let sql = "SELECT position, announced, message FROM inbox
        WHERE mailbox = (SELECT position FROM mailboxes WHERE name = ?1)
        AND ended_at IS NULL AND announced IN (?2, ?3) ORDER BY position";
    let mut rows = connection.query(sql, (name, NEW, QUIET)).await?;
    let (mut from, mut told) = nothing();
    while let Some(row) = rows.next().await? {
        let position = row.get(0)?;
        if heard.contains(&position) {
            continue;
        }
        if row.get::<i64>(1)? == NEW {
            told.newest = Some(position);
        }
        told.positions.push(position);
        from.push(Sender::of(from_json(row.get(2)?)?));
    }
    match told.newest {
        Some(_) => Ok((from, told)),
        None => Ok(nothing()),
    }
}

/// What was listed meanwhile has its mark already.
async fn mark(connection: &Connection, told: &[i64]) -> Result<(), StoreError> {
    let sql = "UPDATE inbox SET announced = CASE announced WHEN ?2 THEN ?4 ELSE ?5 END
        WHERE position = ?1 AND announced IN (?2, ?3)";
    for position in told {
        let row = (*position, NEW, QUIET, ANNOUNCED, QUIET_ANNOUNCED);
        connection.execute(sql, row).await?;
    }
    Ok(())
}

/// Which mailbox gets a message, or what to answer without taking it.
async fn look(
    connection: &Connection,
    now: i64,
    [own, by]: [&MachineKey; 2],
    message: &Verified,
    limits: &Limits,
) -> Result<Result<i64, Received>, StoreError> {
    let message = message.message();
    // Otherwise a machine that received a message could hand it on as if from its author.
    if message.from_machine != *by || message.to_machine != *own {
        return Ok(Err(Received::Refused(Refusal::BadSignature)));
    }
    let from = message.from_machine.to_string();
    let id = message.id.to_string();

    // First of all: what was accepted once is never refused later.
    let sql = "SELECT count(*) FROM inbox WHERE from_machine = ?1 AND id = ?2";
    if count(connection, sql, (from.as_str(), id.as_str())).await? > 0 {
        return Ok(Err(Received::Accepted));
    }
    if message.bytes() > limits.message_bytes {
        return Ok(Err(Received::Refused(Refusal::TooLarge)));
    }
    let (to, by) = (&message.to, &message.from_machine);
    let Some(mailbox) = recipient(connection, now, to, by, message.in_reply_to).await? else {
        return Ok(Err(Received::Refused(Refusal::UnknownRecipient)));
    };
    let sql = "SELECT count(*) FROM inbox WHERE mailbox = ?1 AND ended_at IS NULL";
    let waiting = count(connection, sql, (mailbox,)).await?;
    if waiting >= i64::from(limits.mailbox_messages) {
        return Ok(Err(Received::Refused(Refusal::MailboxFull)));
    }
    // Other machines together fill at most half, so this machine's sessions find room. Rounded up, so
    // that they can still reach a mailbox of one; that one they can fill.
    if message.from_machine != message.to_machine {
        let sql = "SELECT count(*) FROM inbox
            WHERE mailbox = ?1 AND ended_at IS NULL AND from_machine <> ?2";
        let theirs = count(connection, sql, (mailbox, message.to_machine.to_string())).await?;
        if theirs >= i64::from(limits.mailbox_messages.div_ceil(2)) {
            return Ok(Err(Received::Refused(Refusal::MailboxFull)));
        }
    }
    Ok(Ok(mailbox))
}

/// The step of [`Store::receive`], after [`expire_received`].
pub async fn take(
    connection: &Connection,
    now: i64,
    [own, by]: [&MachineKey; 2],
    message: &Verified,
    expires_in: Duration,
    limits: &Limits,
) -> Result<Received, StoreError> {
    let mailbox = match look(connection, now, [own, by], message, limits).await? {
        Ok(mailbox) => mailbox,
        Err(answer) => return Ok(answer),
    };
    let expires_at = now + milliseconds(expires_in.min(EXPIRY_MAX));
    let message = message.message();
    let from = message.from_machine.to_string();
    let id = message.id.to_string();
    // An answer finds the one that asked also when that is closed.
    open(connection, now, mailbox).await?;
    let sql = "INSERT INTO inbox
        (from_machine, id, mailbox, state, message, expires_at, from_session, to_session,
            arrived_at, bytes, depth, announced, in_reply_to)
        VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)";
    let row = (
        from,
        id,
        mailbox,
        word(State::Waiting),
        to_json(message),
        expires_at,
        message.from.to_string(),
        message.to.to_string(),
        now,
        length(message),
        i64::from(message.depth),
        match message.wakes() {
            true => NEW,
            false => QUIET,
        },
        message.in_reply_to.map(|id| id.to_string()),
    );
    if message.from_machine == message.to_machine {
        // The outbox here notes that it was delivered.
        connection.execute(sql, row).await?;
    } else {
        change(connection, now, Step::Arrived, Way::Received, sql, row).await?;
    }
    Ok(Received::Accepted)
}
