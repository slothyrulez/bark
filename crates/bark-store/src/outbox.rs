use std::time::Duration;

use bark_proto::{
    Acked, EXPIRY_MAX, End, MachineKey, Message, MessageId, Notice, Notices, Reason, Refusal, Sent,
    SessionName, Step, TEXT_MAX, Verified,
};
use turso::Connection;

use crate::history::{Way, change};
use crate::mailbox::{Receipt, answer};
use crate::store::whole;
use crate::values::{
    count, first, from_json, from_word, length, milliseconds, parsed, read_messages, size, to_json,
    unreadable, word,
};
use crate::{FilesFrom, Store, StoreError};

/// Notices that nobody has seen, and those that `inbox` has listed but nobody has acknowledged.
pub const NOTICE_NEW: i64 = 0;
pub const NOTICE_LISTED: i64 = 3;

/// Which messages their sender has to be told about. The index for them has the same words.
pub const NOTICES: &str =
    "(state = 'refused' OR state = 'expired') AND broadcast IS NULL AND notice <> 2";

/// The turn behind all others. `max(turn)` would read all of them each time.
const LAST: &str = "coalesce((SELECT turn FROM outbox ORDER BY turn DESC LIMIT 1), 0) + 1";

/// A message to send now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Offer {
    /// What the outbox knows it by. Another one in the message means that it was changed.
    pub id: MessageId,
    pub message: Message,
    pub expires_in: Duration,
}

/// The outbox. A message stays in it until the machine it is for has it on disk or refuses it for
/// good. An answer that comes twice, or from the wrong machine, never changes how a message ended.
impl Store {
    /// Keeps messages until the other side has them. A reply also ends the message it answers, in the
    /// mailbox of its sender, and says what that did. All of it happens, or nothing.
    pub async fn queue(
        &mut self,
        messages: &[Verified],
        expires_in: Duration,
    ) -> Result<Option<Acked>, StoreError> {
        self.keep(None, messages, expires_in, None).await
    }

    /// [`Store::queue`] for the copies of a broadcast, one for each recipient. It has an id of its own.
    pub async fn queue_copies(
        &mut self,
        broadcast: MessageId,
        messages: &[Verified],
        expires_in: Duration,
    ) -> Result<(), StoreError> {
        let kept = self.keep(Some(broadcast), messages, expires_in, None).await;
        kept.map(|_| ())
    }

    /// Who got a copy of a broadcast from this mailbox, and which. Empty if it sent no such broadcast.
    pub async fn copies(
        &self,
        from: &SessionName,
        broadcast: MessageId,
    ) -> Result<Vec<(MachineKey, SessionName, MessageId)>, StoreError> {
        let sql = "SELECT to_machine, to_session, id FROM outbox
            WHERE from_mailbox = (SELECT position FROM mailboxes WHERE name = ?1)
            AND broadcast = ?2 ORDER BY position";
        let row = (from.to_string(), broadcast.to_string());
        let mut rows = self.connection.query(sql, row).await?;
        let mut copies = Vec::new();
        while let Some(row) = rows.next().await? {
            copies.push((
                parsed(row.get(0)?)?,
                parsed(row.get(1)?)?,
                parsed(row.get(2)?)?,
            ));
        }
        Ok(copies)
    }

    pub(crate) async fn keep(
        &mut self,
        broadcast: Option<MessageId>,
        messages: &[Verified],
        expires_in: Duration,
        files_from: Option<&FilesFrom>,
    ) -> Result<Option<Acked>, StoreError> {
        let now = self.now();
        whole(&mut self.connection, async |step| {
            keep(step, now, broadcast, messages, expires_in, files_from).await
        })
        .await
    }

    /// The messages that wait for a machine, oldest first.
    pub async fn queued(&self, to: &MachineKey) -> Result<Vec<Message>, StoreError> {
        let sql = "SELECT message FROM outbox WHERE to_machine = ?1 AND state = 'queued'
            ORDER BY position";
        read_messages(self.connection.query(sql, (to.to_string(),)).await?).await
    }

    /// What to send to a machine now: the oldest message of each queue, at most `at_most`. A queue
    /// is one sender and one name. Its next message waits for the answer to this one, which
    /// keeps the order. A message whose mailbox was full goes behind all that wait now, so it never
    /// blocks them, and behind none that come later, so it gets its turn. Offering changes nothing.
    ///
    /// Of the messages with files only the first is named: a machine takes one at a time, and many would leave no
    /// place for those without.
    pub async fn offered(&self, to: &MachineKey, at_most: u32) -> Result<Vec<Offer>, StoreError> {
        offered(&self.connection, self.now(), to, at_most).await
    }

    /// Machine `by` has the message on disk.
    pub async fn accepted(&mut self, by: &MachineKey, id: MessageId) -> Result<(), StoreError> {
        let now = self.now();
        whole(&mut self.connection, async |step| {
            accepted(step, now, by, id).await
        })
        .await
    }

    /// Machine `by` did not take the message. Either it stays queued, or it ends here and its
    /// sender gets a notice.
    pub async fn refused(
        &mut self,
        by: &MachineKey,
        id: MessageId,
        reason: Refusal,
    ) -> Result<(), StoreError> {
        let now = self.now();
        whole(&mut self.connection, async |step| {
            refused(step, now, by, id, reason).await
        })
        .await
    }

    /// Machine `by` had the message, and says how it ended. Its answer that it has the message may
    /// have been lost, so the message may still be queued here. The caller confirms the receipt
    /// afterwards, also one that changed nothing.
    pub async fn ended(&mut self, by: &MachineKey, receipt: Receipt) -> Result<(), StoreError> {
        let now = self.now();
        whole(&mut self.connection, async |step| {
            ended(step, now, by, receipt).await
        })
        .await
    }

    /// `None` if it was never sent from here.
    pub async fn sent(&self, id: MessageId) -> Result<Option<Sent>, StoreError> {
        let sql = "SELECT state FROM outbox WHERE id = ?1";
        let mut rows = self.connection.query(sql, (id.to_string(),)).await?;
        match rows.next().await? {
            Some(row) => from_word(row.get(0)?).map(Some),
            None => Ok(None),
        }
    }

    /// How far a message from this mailbox has come, and why if it was refused or its queue has to
    /// wait. `None` if it sent no such message. Its sender sees the answer, so a notice about it
    /// counts as shown.
    pub async fn fate(
        &mut self,
        from: &SessionName,
        id: MessageId,
    ) -> Result<Option<(Sent, Option<Reason>)>, StoreError> {
        let (from, id) = (from.to_string(), id.to_string());
        whole(&mut self.connection, async |step| {
            // A queue waits for the one that was not taken.
            let sql = "SELECT state, CASE state WHEN 'queued' THEN (
                    SELECT max(held.held_for) FROM outbox held
                    WHERE held.from_mailbox = own.from_mailbox AND held.to_machine = own.to_machine
                    AND held.to_session = own.to_session AND held.state = 'queued'
                ) ELSE reason END
                FROM outbox own
                WHERE from_mailbox = (SELECT position FROM mailboxes WHERE name = ?1) AND id = ?2";
            let row = (from, id.as_str());
            let mut rows = step.query(sql, row).await?;
            let Some(row) = rows.next().await? else {
                return Ok(None);
            };
            let state = from_word(row.get(0)?)?;
            let reason: Option<String> = row.get(1)?;
            let reason = reason.map(from_word).transpose()?;
            if matches!(state, Sent::Refused | Sent::Expired) {
                let sql = "UPDATE outbox SET notice = 1 WHERE id = ?1 AND notice = 0";
                step.execute(sql, (id.as_str(),)).await?;
            }
            Ok(Some((state, reason)))
        })
        .await
    }

    /// What a session has to be told: which of its messages ended without being read, in the order in
    /// which they ended. Each is repeated until `told`. Never a copy of a broadcast: it asked for no
    /// answer, and there may be many.
    pub async fn notices(
        &mut self,
        to: &SessionName,
        at_most: usize,
    ) -> Result<Notices, StoreError> {
        let to = to.to_string();
        whole(&mut self.connection, async |step| {
            let sql = format!(
                "SELECT id, state, reason, to_session, to_machine, notice, delivered_at IS NOT NULL
                FROM outbox
                WHERE from_mailbox = (SELECT position FROM mailboxes WHERE name = ?1)
                AND {NOTICES} ORDER BY ended_at, position"
            );
            let mut rows = step.query(sql, (to,)).await?;
            let (mut notices, mut fresh, mut more) = (Vec::new(), Vec::new(), 0);
            while let Some(row) = rows.next().await? {
                if notices.len() >= at_most {
                    more += 1;
                    continue;
                }
                let id: String = row.get(0)?;
                let (to, to_machine): (String, String) = (row.get(3)?, row.get(4)?);
                let reason: Option<String> = row.get(2)?;
                notices.push(Notice {
                    id: id.parse().map_err(|_| unreadable())?,
                    to: to.parse().map_err(|_| unreadable())?,
                    to_machine: to_machine.parse().map_err(|_| unreadable())?,
                    end: from_word(row.get(1)?)?,
                    reason: reason.map(from_word).transpose()?,
                    delivered: row.get(6)?,
                });
                if row.get::<i64>(5)? != NOTICE_LISTED {
                    fresh.push(id);
                }
            }
            for id in fresh {
                let sql = "UPDATE outbox SET notice = ?2 WHERE id = ?1";
                step.execute(sql, (id, NOTICE_LISTED)).await?;
            }
            Ok(Notices { notices, more })
        })
        .await
    }

    /// The session knows how its message ended. `Unknown` if no such notice was shown to it: else
    /// another machine could hide one, with a message that has the same id.
    pub async fn told(&mut self, to: &SessionName, id: MessageId) -> Result<Acked, StoreError> {
        whole(&mut self.connection, async |step| told(step, to, id).await).await
    }
}

/// The step of [`Store::queue`] and [`Store::queue_copies`].
pub async fn keep(
    connection: &Connection,
    now: i64,
    broadcast: Option<MessageId>,
    messages: &[Verified],
    expires_in: Duration,
    files_from: Option<&FilesFrom>,
) -> Result<Option<Acked>, StoreError> {
    // A longer one may not fit in a frame, and what cannot be sent would block its queue for ever.
    let long = |message: &Verified| message.message().bytes() > TEXT_MAX;
    if messages.iter().any(long) {
        return Err(StoreError::TooLong);
    }
    let expires_at = now + milliseconds(expires_in.min(EXPIRY_MAX));
    let mut answered = None;
    for message in messages {
        let message = message.message();
        let id = message.id.to_string();
        let sql = "SELECT 1 FROM outbox WHERE id = ?1";
        let mut same = connection.query(sql, (id,)).await?;
        if same.next().await?.is_some() {
            return Err(StoreError::IdUsed);
        }
        if let Some(id) = message.in_reply_to {
            let (by, to) = (&message.from, &message.to_machine);
            let acked = answer(connection, now, by, to, id).await?;
            answered.get_or_insert(acked);
        }
        let sql = format!(
            "INSERT INTO outbox
            (id, from_session, from_mailbox, to_machine, to_session, state, message,
                expires_at, queued_at, bytes, broadcast, here, in_reply_to, files_from, turn)
            VALUES (?1, ?2, (SELECT position FROM mailboxes WHERE name = ?2),
                ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, {LAST})"
        );
        let row = (
            message.id.to_string(),
            message.from.to_string(),
            message.to_machine.to_string(),
            message.to.to_string(),
            word(Sent::Queued),
            to_json(message),
            expires_at,
            now,
            length(message),
            broadcast.map(|id| id.to_string()),
            message.from_machine == message.to_machine,
            message.in_reply_to.map(|id| id.to_string()),
            // What stays on this machine was copied.
            files_from
                .filter(|_| message.from_machine != message.to_machine && !message.files.is_empty())
                .map(FilesFrom::to_bytes),
        );
        change(connection, now, Step::Queued, Way::Sent, &sql, row).await?;
    }
    Ok(answered)
}

/// The question of [`Store::offered`].
pub async fn offered(
    connection: &Connection,
    now: i64,
    to: &MachineKey,
    at_most: u32,
) -> Result<Vec<Offer>, StoreError> {
    let sql =
        "SELECT message, expires_at, id, files_from IS NOT NULL FROM outbox WHERE position IN (
            SELECT min(position) FROM outbox
            WHERE to_machine = ?1 AND state = 'queued' AND expires_at > ?2
            GROUP BY from_mailbox, to_session
        ) ORDER BY turn LIMIT ?3";
    // At most all with files but the first are left out.
    let files = "SELECT count(*) FROM outbox WHERE files_from IS NOT NULL AND to_machine = ?1";
    let files = count(connection, files, (to.to_string(),)).await?;
    let values = (to.to_string(), now, i64::from(at_most) + files);
    let mut rows = connection.query(sql, values).await?;
    let (mut offered, mut names_files) = (Vec::new(), false);
    while let Some(row) = rows.next().await? {
        let expires_at: i64 = row.get(1)?;
        let has_files: bool = row.get(3)?;
        if has_files && std::mem::replace(&mut names_files, true) {
            continue;
        }
        if offered.len() == size(at_most.into()) {
            break;
        }
        offered.push(Offer {
            id: parsed(row.get(2)?)?,
            message: from_json(row.get(0)?)?,
            // Never a deadline that has passed: only the time that is left.
            expires_in: Duration::from_millis(u64::try_from(expires_at - now).unwrap_or(0)),
        });
    }
    Ok(offered)
}

/// The step of [`Store::accepted`].
pub async fn accepted(
    connection: &Connection,
    now: i64,
    by: &MachineKey,
    id: MessageId,
) -> Result<(), StoreError> {
    let sql = "UPDATE outbox SET state = ?4, delivered_at = ?5, message = NULL, files_from = NULL
        WHERE id = ?1 AND to_machine = ?2 AND state = ?3";
    let row = (
        id.to_string(),
        by.to_string(),
        word(Sent::Queued),
        word(Sent::Delivered),
        now,
    );
    change(connection, now, Step::Delivered, Way::Sent, sql, row).await?;
    Ok(())
}

/// The step of [`Store::refused`].
pub async fn refused(
    connection: &Connection,
    now: i64,
    by: &MachineKey,
    id: MessageId,
    reason: Refusal,
) -> Result<(), StoreError> {
    let (id, by, queued) = (id.to_string(), by.to_string(), word(Sent::Queued));
    if !reason.is_retryable() {
        let sql = "UPDATE outbox SET state = ?4, ended_at = ?5, reason = ?6, message = NULL,
                files_from = NULL
            WHERE id = ?1 AND to_machine = ?2 AND state = ?3";
        let row = (id, by, queued, word(Sent::Refused), now, word(reason));
        let refused = Step::Refused(Some(reason.into()));
        change(connection, now, refused, Way::Sent, sql, row).await?;
        return Ok(());
    }
    // It is tried again and again, and only the first time is a step.
    let sql = "UPDATE outbox SET held_for = ?4
        WHERE id = ?1 AND to_machine = ?2 AND state = ?3 AND held_for IS NOT ?4";
    let row = (id.clone(), by.clone(), queued.clone(), word(reason));
    change(connection, now, Step::HeldBack(reason), Way::Sent, sql, row).await?;
    let sql = format!(
        "UPDATE outbox SET turn = {LAST}, held_at = ?4
        WHERE id = ?1 AND to_machine = ?2 AND state = ?3"
    );
    connection.execute(sql, (id, by, queued, now)).await?;
    Ok(())
}

/// The step of [`Store::ended`].
pub async fn ended(
    connection: &Connection,
    now: i64,
    by: &MachineKey,
    receipt: Receipt,
) -> Result<(), StoreError> {
    let sql = "UPDATE outbox SET state = ?3, ended_at = ?4, message = NULL, files_from = NULL
        WHERE id = ?1 AND to_machine = ?2 AND ended_at IS NULL";
    let row = (
        receipt.id.to_string(),
        by.to_string(),
        word(receipt.end),
        now,
    );
    let end = match receipt.end {
        End::Acked => Step::Acked,
        End::Refused => Step::Refused(None),
        End::Expired => Step::Expired,
    };
    change(connection, now, end, Way::Sent, sql, row).await?;
    Ok(())
}

/// The step of [`Store::told`].
pub async fn told(
    connection: &Connection,
    to: &SessionName,
    id: MessageId,
) -> Result<Acked, StoreError> {
    let sql = "SELECT notice FROM outbox
        WHERE from_mailbox = (SELECT position FROM mailboxes WHERE name = ?1) AND id = ?2";
    let row = (to.to_string(), id.to_string());
    Ok(match first(connection.query(sql, row).await?).await? {
        None | Some(0) => Acked::Unknown,
        Some(1 | NOTICE_LISTED) => {
            let sql = "UPDATE outbox SET notice = 2 WHERE id = ?1";
            connection.execute(sql, (id.to_string(),)).await?;
            Acked::Now
        }
        Some(_) => Acked::Before,
    })
}

/// Only what is still here. What the other side has ends there.
pub async fn expire_queued(connection: &Connection, now: i64) -> Result<(), StoreError> {
    // Once for each queue that waits, not for each message: thousands may end at once.
    let sql = "SELECT DISTINCT from_mailbox, to_machine, to_session, held_for FROM outbox
        WHERE state = ?1 AND held_for IS NOT NULL";
    let mut rows = connection.query(sql, (word(Sent::Queued),)).await?;
    let mut held: Vec<(Option<i64>, String, String, String)> = Vec::new();
    while let Some(row) = rows.next().await? {
        held.push((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?));
    }
    for (from, machine, to, reason) in held {
        let sql = "UPDATE outbox SET reason = ?6 WHERE state = ?1 AND expires_at <= ?2
            AND from_mailbox = ?3 AND to_machine = ?4 AND to_session = ?5";
        let row = (word(Sent::Queued), now, from, machine, to, reason);
        connection.execute(sql, row).await?;
    }
    let sql = "UPDATE outbox SET state = ?3, ended_at = ?2, message = NULL, files_from = NULL
        WHERE state = ?1 AND expires_at <= ?2";
    let row = (word(Sent::Queued), now, word(Sent::Expired));
    change(connection, now, Step::Expired, Way::Sent, sql, row).await?;
    Ok(())
}
