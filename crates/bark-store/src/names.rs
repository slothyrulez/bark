use std::ffi::OsStr;
use std::num::NonZeroU32;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::time::Duration;

use bark_proto::{NAME_MAX, SessionName};
use serde::{Deserialize, Serialize};
use turso::Connection;

use crate::history::{self, Subject};
use crate::outbox::NOTICES;
use crate::store::whole;
use crate::values::{count, first, milliseconds, parsed, unreadable};
use crate::{Store, StoreError};

/// How long an old name leads to the new one.
pub const FORWARDED: Duration = Duration::from_secs(7 * 24 * 60 * 60);

/// What a renaming did.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Renamed {
    Done,
    /// Another mailbox has that name, or had it and still gets its mail.
    Taken,
    /// There is no such mailbox.
    Unknown,
}

/// Who has which mailbox. A mailbox outlives its session, and belongs to the folder where that
/// session started. After a start of the node no session is live until it comes back.
impl Store {
    /// Gives a session a mailbox of its folder: the one it had `before`, if that is free, otherwise the
    /// oldest free one with a default name, or else a new one. A chosen name says whose mail it gets.
    pub async fn enter(
        &mut self,
        folder: &Path,
        before: Option<&SessionName>,
    ) -> Result<SessionName, StoreError> {
        self.enter_one_of(folder, before.as_slice()).await
    }

    /// [`enter`](Self::enter) for a session that may have had one of several. The first free one counts.
    pub async fn enter_one_of(
        &mut self,
        folder: &Path,
        before: &[&SessionName],
    ) -> Result<SessionName, StoreError> {
        let (now, live) = (self.now(), &self.live);
        let key = folder.as_os_str().as_bytes().to_vec();
        let name = whole(&mut self.connection, async |step| {
            // It may have been renamed just before the node stopped, so by its old name too.
            let mut had = Vec::new();
            for name in before {
                had.extend(resolve(step, now, name).await?);
            }
            let sql = "SELECT position, name FROM mailboxes WHERE folder = ?1 ORDER BY position";
            let mut rows = step.query(sql, (key.clone(),)).await?;
            let mut free = Vec::new();
            while let Some(row) = rows.next().await? {
                let (position, name): (i64, String) = (row.get(0)?, row.get(1)?);
                let name: SessionName = name.parse().map_err(|_| unreadable())?;
                if !live.contains(&name) {
                    free.push((position, name));
                }
            }
            let own = had
                .iter()
                .find_map(|had| free.iter().find(|(position, _)| position == had));
            let unnamed = || free.iter().find(|(_, name)| is_default(folder, name));
            if own.is_none()
                && let Some((position, _)) = unnamed()
            {
                // It is no longer that of whoever had it.
                let sql = "UPDATE mailboxes SET conversation = NULL WHERE position = ?1";
                step.execute(sql, (*position,)).await?;
            }
            if let Some((_, name)) = own.or_else(unnamed) {
                touch(step, name, now).await?;
                return Ok(name.clone());
            }
            let mut number = 1;
            let name = loop {
                let name = default_name(folder, number);
                if resolve(step, now, &name).await?.is_none()
                    && !signs(step, now, &name, None).await?
                {
                    break name;
                }
                number += 1;
            };
            // It hears only of pairings that come after it.
            let sql = "INSERT INTO mailboxes (name, folder, used_at, pairings_seen)
                VALUES (?1, ?2, ?3, (SELECT last FROM history_ends))";
            step.execute(sql, (name.to_string(), key.clone(), now))
                .await?;
            Ok(name)
        })
        .await?;
        self.live.insert(name.clone());
        Ok(name)
    }

    /// The mailbox of this folder whose last session had this conversation.
    pub async fn mailbox_of(
        &self,
        folder: &Path,
        conversation: &str,
    ) -> Result<Option<SessionName>, StoreError> {
        let folder = folder.as_os_str().as_bytes().to_vec();
        let sql = "SELECT name FROM mailboxes WHERE conversation = ?1 AND folder = ?2";
        let mut rows = self.connection.query(sql, (conversation, folder)).await?;
        match rows.next().await? {
            Some(row) => Ok(Some(parsed(row.get(0)?)?)),
            None => Ok(None),
        }
    }

    /// The session in this mailbox has this conversation now. Only what sessions say, so it never
    /// takes one from a mailbox in use, nor from one with a chosen name: nobody would get that back.
    /// Nor from another folder: whatever a session starts there says the same.
    pub async fn remember(
        &mut self,
        name: &SessionName,
        conversation: &str,
    ) -> Result<(), StoreError> {
        let (live, name) = (&self.live, name.to_string());
        whole(&mut self.connection, async |step| {
            let sql = "SELECT name, folder FROM mailboxes WHERE conversation = ?1
                AND folder = (SELECT folder FROM mailboxes WHERE name = ?2)";
            let mut rows = step.query(sql, (conversation, name.clone())).await?;
            if let Some(row) = rows.next().await? {
                let before: SessionName = parsed(row.get(0)?)?;
                let folder: Vec<u8> = row.get(1)?;
                let is_chosen = !is_default(Path::new(OsStr::from_bytes(&folder)), &before);
                if before.as_str() == name || live.contains(&before) || is_chosen {
                    return Ok(());
                }
            }
            drop(rows);
            let sql = "UPDATE mailboxes SET conversation = NULL WHERE conversation = ?1
                AND folder = (SELECT folder FROM mailboxes WHERE name = ?2)";
            step.execute(sql, (conversation, name.clone())).await?;
            let sql = "UPDATE mailboxes SET conversation = ?2 WHERE name = ?1";
            step.execute(sql, (name.clone(), conversation)).await?;
            Ok(())
        })
        .await
    }

    /// The session is gone. Its mailbox keeps its messages, and waits for the next one.
    pub async fn leave(&mut self, name: &SessionName) -> Result<(), StoreError> {
        self.live.remove(name);
        touch(&self.connection, name, self.now()).await
    }

    /// The mailbox that gets the mail to a name, also to one that it had before. `None` if there is
    /// none. Two names may lead to one mailbox.
    pub async fn leads_to(&self, name: &SessionName) -> Result<Option<i64>, StoreError> {
        resolve(&self.connection, self.now(), name).await
    }

    /// Every mailbox by name, and whether it has a session now.
    pub async fn mailboxes(&self) -> Result<Vec<(SessionName, bool)>, StoreError> {
        let sql = "SELECT name FROM mailboxes ORDER BY name";
        let mut rows = self.connection.query(sql, ()).await?;
        let mut mailboxes = Vec::new();
        while let Some(row) = rows.next().await? {
            let name: String = row.get(0)?;
            let name = name.parse().map_err(|_| unreadable())?;
            let live = self.live.contains(&name);
            mailboxes.push((name, live));
        }
        Ok(mailboxes)
    }

    /// Mail to the old name arrives here for 7 more days. If a closed session of the same folder has the
    /// name, this one goes on in that mailbox, unless something of its own would stay behind.
    pub async fn rename(
        &mut self,
        from: &SessionName,
        to: &SessionName,
    ) -> Result<Renamed, StoreError> {
        let (now, live) = (self.now(), &self.live);
        let renamed = whole(&mut self.connection, async |step| {
            let Some(mailbox) = named(step, from).await? else {
                return Ok(Renamed::Unknown);
            };
            if from == to {
                return Ok(Renamed::Done);
            }
            if live.contains(from)
                && !live.contains(to)
                && take_over(step, now, (mailbox, from), to).await?
            {
                return Ok(Renamed::Done);
            }
            // It may take back a name that it had.
            if resolve(step, now, to)
                .await?
                .is_some_and(|owner| owner != mailbox)
                || signs(step, now, to, Some(mailbox)).await?
            {
                return Ok(Renamed::Taken);
            }
            let sql = "UPDATE mailboxes SET name = ?2 WHERE position = ?1";
            step.execute(sql, (mailbox, to.to_string())).await?;
            let sql = "DELETE FROM forwards WHERE name = ?1";
            step.execute(sql, (to.to_string(),)).await?;
            forward(step, now, from, mailbox).await?;
            let names = Subject {
                from: from.to_string(),
                to: to.to_string(),
                ..Subject::default()
            };
            history::add(step, now, "renamed", "", vec![names]).await?;
            Ok(Renamed::Done)
        })
        .await?;
        if renamed == Renamed::Done && self.live.remove(from) {
            self.live.insert(to.clone());
        }
        Ok(renamed)
    }
}

/// Whether the session of `own` goes on in the mailbox `to`, which nobody uses. Its own one is new and
/// empty, and ends. Its name leads to the other one.
async fn take_over(
    step: &Connection,
    now: i64,
    (own, name): (i64, &SessionName),
    to: &SessionName,
) -> Result<bool, StoreError> {
    let sql = "SELECT other.position, own.folder FROM mailboxes AS other, mailboxes AS own
        WHERE other.name = ?1 AND own.position = ?2 AND other.folder = own.folder
        AND other.position <> own.position";
    let mut rows = step.query(sql, (to.to_string(), own)).await?;
    let Some(row) = rows.next().await? else {
        return Ok(false);
    };
    let (other, folder): (i64, Vec<u8>) = (row.get(0)?, row.get(1)?);
    drop(rows);
    if !is_default(Path::new(OsStr::from_bytes(&folder)), name) {
        return Ok(false);
    }
    let sql = format!(
        "SELECT (SELECT count(*) FROM inbox WHERE mailbox = ?1 AND ended_at IS NULL)
        + (SELECT count(*) FROM outbox WHERE from_mailbox = ?1 AND (ended_at IS NULL OR {NOTICES}))"
    );
    if count(step, &sql, (own,)).await? > 0 {
        return Ok(false);
    }
    let sql = "UPDATE mailboxes SET used_at = ?3,
        conversation = (SELECT conversation FROM mailboxes WHERE position = ?1) WHERE position = ?2";
    step.execute(sql, (own, other, now)).await?;
    step.execute("DELETE FROM mailboxes WHERE position = ?1", (own,))
        .await?;
    let sql = "UPDATE forwards SET mailbox = ?2 WHERE mailbox = ?1";
    step.execute(sql, (own, other)).await?;
    forward(step, now, name, other).await?;
    let names = Subject {
        from: name.to_string(),
        to: to.to_string(),
        ..Subject::default()
    };
    history::add(step, now, "renamed", "", vec![names]).await?;
    Ok(true)
}

/// Mail to this name goes to that mailbox for some days.
async fn forward(
    step: &Connection,
    now: i64,
    name: &SessionName,
    mailbox: i64,
) -> Result<(), StoreError> {
    // An old one may have run out, and is not swept yet.
    step.execute("DELETE FROM forwards WHERE name = ?1", (name.to_string(),))
        .await?;
    let sql = "INSERT INTO forwards (name, mailbox, until) VALUES (?1, ?2, ?3)";
    let until = now + milliseconds(FORWARDED);
    step.execute(sql, (name.to_string(), mailbox, until))
        .await?;
    Ok(())
}

/// The mailbox that has this name now.
pub async fn named(connection: &Connection, name: &SessionName) -> Result<Option<i64>, StoreError> {
    let sql = "SELECT position FROM mailboxes WHERE name = ?1";
    first(connection.query(sql, (name.to_string(),)).await?).await
}

/// The mailbox that gets the mail for a name, which may be an old one.
pub async fn resolve(
    connection: &Connection,
    now: i64,
    name: &SessionName,
) -> Result<Option<i64>, StoreError> {
    let sql = "SELECT position FROM mailboxes WHERE name = ?1
        UNION ALL SELECT mailbox FROM forwards WHERE name = ?1 AND until > ?2";
    first(connection.query(sql, (name.to_string(), now)).await?).await
}

/// Whether a message that can still be read bears this name, and is from another mailbox than `own`. If
/// that name were given again, the message would seem to be from the new session.
async fn signs(
    connection: &Connection,
    now: i64,
    name: &SessionName,
    own: Option<i64>,
) -> Result<bool, StoreError> {
    let sql = "SELECT from_mailbox FROM outbox WHERE from_session = ?1 AND ended_at IS NULL
        AND expires_at > ?2 GROUP BY from_mailbox";
    let mut rows = connection.query(sql, (name.to_string(), now)).await?;
    while let Some(row) = rows.next().await? {
        if own.is_none() || row.get::<Option<i64>>(0)? != own {
            return Ok(true);
        }
    }
    Ok(false)
}

impl Store {
    /// Of the mailbox that gets the mail for this name.
    pub(crate) async fn current_name(
        &self,
        now: i64,
        name: &SessionName,
    ) -> Result<Option<SessionName>, StoreError> {
        let Some(mailbox) = resolve(&self.connection, now, name).await? else {
            return Ok(None);
        };
        let sql = "SELECT name FROM mailboxes WHERE position = ?1";
        let mut rows = self.connection.query(sql, (mailbox,)).await?;
        let row = rows.next().await?;
        row.map(|row| parsed(row.get(0)?)).transpose()
    }
}

/// Notes that a mailbox has, or just had, a session.
pub async fn touch(
    connection: &Connection,
    name: &SessionName,
    now: i64,
) -> Result<(), StoreError> {
    let sql = "UPDATE mailboxes SET used_at = ?2 WHERE name = ?1";
    connection.execute(sql, (name.to_string(), now)).await?;
    Ok(())
}

/// Whether a session of this folder could have it without a renaming.
fn is_default(folder: &Path, name: &SessionName) -> bool {
    let number = name.as_str().rsplit_once('-');
    let number = number.and_then(|(_, number)| number.parse::<NonZeroU32>().ok());
    let numbers = [Some(NonZeroU32::MIN), number];
    let mut numbers = numbers.into_iter().flatten();
    numbers.any(|number| default_name(folder, number.get()) == *name)
}

/// The folder's own name, with what a name cannot hold turned into `-`.
fn default_name(folder: &Path, number: u32) -> SessionName {
    let own = folder.file_name().unwrap_or_default().to_string_lossy();
    let allowed = |c: char| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.');
    let plain = own.replace(|c| !allowed(c), "-").to_ascii_lowercase();
    let plain = plain.trim_start_matches(|c: char| !c.is_ascii_alphanumeric());
    let plain = match plain.trim_end_matches('-') {
        "" => "session".to_owned(),
        plain => match plain.parse::<SessionName>() {
            Ok(name) if name.passes_for_another() => format!("{plain}-session"),
            _ => plain.to_owned(),
        },
    };
    let end = match number {
        1 => String::new(),
        number => format!("-{number}"),
    };
    let start = &plain[..plain.len().min(NAME_MAX - end.len())];
    let name = format!("{start}{end}");
    name.parse().expect("only characters of a name are left")
}
