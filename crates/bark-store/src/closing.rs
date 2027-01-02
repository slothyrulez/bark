//! Mailboxes of sessions that have ended and left nothing behind. Each gives its name back, and keeps its
//! number: whoever goes on with its conversation gets it, and so does a late answer.

use std::collections::HashSet;
use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::time::Duration;

use bark_proto::{MachineKey, MessageId, SessionName};
use turso::Connection;

use crate::names::{
    HEARD, MOVED, TAKEN_BACK, TRIED, free_name, leads_nowhere, may_have, name_of, renaming,
};
use crate::outbox::NOTICES;
use crate::store::whole;
use crate::values::{first, parsed, unreadable};
use crate::{Store, StoreError};

/// Why a session has to hear the name of its mailbox.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Anew {
    /// It goes on in another mailbox than it knows, or that opened with another name.
    Moved,
    /// Its mailbox got the name of its title.
    Titled,
}

/// What a mailbox takes along when it closes, and brings back as it was. Two more change if its name does.
const REST: &str = "folder, used_at, pairings_seen, conversation, process, agent, id, came_at";

impl Store {
    /// Whether the session of this mailbox has to hear its name, and why: it is another one than the session knows. It
    /// is said once, also if the node started again since.
    pub async fn named_anew(&mut self, name: &SessionName) -> Result<Option<Anew>, StoreError> {
        // Each prompt asks this, and mostly there is nothing to write.
        let sql = "SELECT unheard FROM mailboxes WHERE name = ?1";
        let its = self.connection.query(sql, (name.to_string(),)).await?;
        let why = match first(its).await? {
            None | Some(HEARD) => return Ok(None),
            Some(TRIED | TAKEN_BACK) => Anew::Titled,
            Some(_) => Anew::Moved,
        };
        let sql = "UPDATE mailboxes SET unheard = ?2 WHERE name = ?1";
        let row = (name.to_string(), HEARD);
        self.connection.execute(sql, row).await?;
        Ok(Some(why))
    }

    /// The mailbox in which this message from machine `by` lies.
    pub async fn lies_in(
        &self,
        by: &MachineKey,
        id: MessageId,
    ) -> Result<Option<SessionName>, StoreError> {
        let sql = "SELECT mailbox FROM inbox WHERE from_machine = ?1 AND id = ?2";
        let rows = self.connection.query(sql, (by.to_string(), id.to_string()));
        match first(rows.await?).await? {
            Some(mailbox) => name_of(&self.connection, mailbox).await,
            None => Ok(None),
        }
    }

    /// How long ago the last session was there that had a mailbox with this name, if that is closed.
    pub async fn closed_for(&self, name: &SessionName) -> Result<Option<Duration>, StoreError> {
        let sql = "SELECT max(used_at) FROM closed WHERE name = ?1";
        let mut rows = self.connection.query(sql, (name.to_string(),)).await?;
        let row = rows.next().await?.expect("a maximum is one row");
        let last = row.get::<Option<i64>>(0)?;
        let passed = |last| u64::try_from(self.now() - last).unwrap_or(0);
        Ok(last.map(|last| Duration::from_millis(passed(last))))
    }

    /// Closes those of these mailboxes that have nothing left: no message that waits, none of their own that is
    /// still open, and no notice that they have not acknowledged. The answer is how many. The caller knows that
    /// their sessions have ended. One that is connected is never closed.
    pub async fn close_empty(&mut self, ended: &[SessionName]) -> Result<usize, StoreError> {
        // Most of the time there is none.
        if ended.is_empty() {
            return Ok(0);
        }
        let sql = format!(
            "SELECT position, name FROM mailboxes
            WHERE NOT EXISTS (SELECT 1 FROM inbox WHERE mailbox = mailboxes.position AND ended_at IS NULL)
            AND NOT EXISTS (SELECT 1 FROM outbox
                WHERE from_mailbox = mailboxes.position AND ended_at IS NULL)
            AND NOT EXISTS (SELECT 1 FROM outbox WHERE from_mailbox = mailboxes.position AND {NOTICES})"
        );
        let mut rows = self.connection.query(&sql, ()).await?;
        let mut empty = Vec::new();
        while let Some(row) = rows.next().await? {
            let name = parsed(row.get(1)?)?;
            if ended.contains(&name) && !self.live.contains(&name) {
                empty.push(row.get(0)?);
            }
        }
        drop(rows);
        if !empty.is_empty() {
            whole(&mut self.connection, async |step| {
                for position in &empty {
                    close(step, *position).await?;
                }
                Ok(())
            })
            .await?;
        }
        Ok(empty.len())
    }
}

async fn close(step: &Connection, position: i64) -> Result<(), StoreError> {
    for sql in [
        &format!(
            "INSERT INTO closed (position, name, titled, unheard, {REST})
            SELECT position, name, titled, unheard, {REST}
            FROM mailboxes WHERE position = ?1"
        ),
        "DELETE FROM mailboxes WHERE position = ?1",
    ] {
        step.execute(sql, (position,)).await?;
    }
    Ok(())
}

/// Opens it if it is closed. It gets its name back, or the next default one if somebody has that by now.
/// When its session was there last stays as it was: mail opens it too.
pub async fn open(step: &Connection, now: i64, position: i64) -> Result<(), StoreError> {
    let sql = "SELECT name, folder FROM closed WHERE position = ?1";
    let mut rows = step.query(sql, (position,)).await?;
    let Some(row) = rows.next().await? else {
        return Ok(());
    };
    let (had, folder): (SessionName, Vec<u8>) = (parsed(row.get(0)?)?, row.get(1)?);
    drop(rows);
    let name = match may_have(step, now, Some(position), &had).await? {
        true => had.clone(),
        false => {
            let folder = Path::new(OsStr::from_bytes(&folder));
            free_name(step, now, folder, &HashSet::new()).await?
        }
    };
    leads_nowhere(step, &name).await?;
    // What says where its name came from holds only for that name.
    let sql = format!(
        "INSERT INTO mailboxes (position, name, titled, unheard, {REST})
        SELECT position, ?2, CASE WHEN name = ?2 THEN titled END,
            CASE WHEN name = ?2 THEN unheard ELSE {MOVED} END, {REST}
        FROM closed WHERE position = ?1"
    );
    step.execute(&sql, (position, name.to_string())).await?;
    step.execute("DELETE FROM closed WHERE position = ?1", (position,))
        .await?;
    if name != had {
        renaming(step, now, &had, &name).await?;
    }
    Ok(())
}

/// The name of the mailbox with this number, which opens if it was closed.
pub async fn opened(step: &Connection, now: i64, position: i64) -> Result<SessionName, StoreError> {
    open(step, now, position).await?;
    name_of(step, position).await?.ok_or_else(unreadable)
}

/// The one that had this name last: it gave the name up, for as long as an old name leads on, and nobody has taken
/// it since. Or else the one that closed last with it, if its session was there after `since`.
pub async fn closed_as(
    connection: &Connection,
    now: i64,
    name: &SessionName,
    since: i64,
) -> Result<Option<i64>, StoreError> {
    let sql = "SELECT position FROM forwards JOIN closed ON position = mailbox
        WHERE forwards.name = ?1 AND until > ?2";
    let its = first(connection.query(sql, (name.to_string(), now)).await?).await?;
    if its.is_some() {
        return Ok(its);
    }
    let sql = "SELECT position FROM closed WHERE name = ?1 AND used_at > ?2
        ORDER BY used_at DESC, position DESC LIMIT 1";
    first(connection.query(sql, (name.to_string(), since)).await?).await
}
