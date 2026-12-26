use std::ffi::OsStr;
use std::num::NonZeroU32;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::time::Duration;

use bark_proto::{AgentName, NAME_MAX, Renamed, SessionName};
use turso::Connection;

use crate::history::{self, Subject};
use crate::store::whole;
use crate::values::{first, milliseconds, parsed, unreadable};
use crate::{Store, StoreError};

/// How long an old name leads to the new one.
pub const FORWARDED: Duration = Duration::from_secs(7 * 24 * 60 * 60);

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
        self.enter_one_of(folder, before.as_slice(), &[], None, None)
            .await
    }

    /// [`enter`](Self::enter) for a session that may have had one of several. The first free one counts.
    /// The `held` ones are not free: their sessions run, and are only not back yet. `process` is its own, and
    /// holds the mailbox for it from the same step on: the node may die right after it. `agent` is the agent
    /// program that it says it is. The mailbox has that from the same step on too, also when it says none.
    pub async fn enter_one_of(
        &mut self,
        folder: &Path,
        before: &[&SessionName],
        held: &[SessionName],
        process: Option<&str>,
        agent: Option<&AgentName>,
    ) -> Result<SessionName, StoreError> {
        let (now, live) = (self.now(), &self.live);
        let agent = agent.map(AgentName::as_str);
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
                if !live.contains(&name) && !held.contains(&name) {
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
                let sql =
                    "UPDATE mailboxes SET conversation = NULL, titled = NULL WHERE position = ?1";
                step.execute(sql, (*position,)).await?;
            }
            if let Some((position, name)) = own.or_else(unnamed) {
                let sql = "UPDATE mailboxes SET process = ?2, agent = ?3 WHERE position = ?1";
                step.execute(sql, (*position, process, agent)).await?;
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
            let sql = "INSERT INTO mailboxes (name, folder, used_at, process, agent, pairings_seen)
                VALUES (?1, ?2, ?3, ?4, ?5, (SELECT last FROM history_ends))";
            let values = (name.to_string(), key.clone(), now, process, agent);
            step.execute(sql, values).await?;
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

    /// The session in this mailbox says which agent program it is, after it entered. No step of a message.
    pub async fn says(&mut self, name: &SessionName, agent: &AgentName) -> Result<(), StoreError> {
        let sql = "UPDATE mailboxes SET agent = ?2 WHERE name = ?1";
        let row = (name.to_string(), agent.as_str());
        self.connection.execute(sql, row).await?;
        Ok(())
    }

    /// Whether a session with this conversation came before.
    pub async fn has_come(&self, conversation: &str) -> Result<bool, StoreError> {
        let sql = "SELECT 1 FROM conversations WHERE id = ?1";
        let mut rows = self.connection.query(sql, (conversation,)).await?;
        Ok(rows.next().await?.is_some())
    }

    /// A session with this conversation is here, in this process. If it left a mailbox behind in another one,
    /// that is its own from the same step on: it would not get it at a second time, and somebody else might.
    pub async fn comes(
        &mut self,
        conversation: &str,
        process: Option<&str>,
        left: Option<&SessionName>,
    ) -> Result<(), StoreError> {
        let now = self.now();
        whole(&mut self.connection, async |step| {
            let sql = "INSERT OR IGNORE INTO conversations (id) VALUES (?1)";
            step.execute(sql, (conversation,)).await?;
            if let Some(left) = left {
                let sql = "UPDATE mailboxes SET process = ?2, conversation = ?3, used_at = ?4
                    WHERE name = ?1";
                step.execute(sql, (left.to_string(), process, conversation, now))
                    .await?;
            }
            Ok(())
        })
        .await?;
        if let Some(left) = left {
            self.live.remove(left);
        }
        Ok(())
    }

    pub async fn is_in(&self, folder: &Path, name: &SessionName) -> Result<bool, StoreError> {
        let folder = folder.as_os_str().as_bytes().to_vec();
        let sql = "SELECT 1 FROM mailboxes WHERE name = ?1 AND folder = ?2";
        let mut rows = self
            .connection
            .query(sql, (name.to_string(), folder))
            .await?;
        Ok(rows.next().await?.is_some())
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

    /// Mail to the old name arrives here for 7 more days.
    pub async fn rename(
        &mut self,
        from: &SessionName,
        to: &SessionName,
    ) -> Result<Renamed, StoreError> {
        let now = self.now();
        let renamed = whole(&mut self.connection, async |step| {
            change(step, now, from, to, CHOSEN).await
        })
        .await?;
        if renamed == Renamed::Done && self.live.remove(from) {
            self.live.insert(to.clone());
        }
        Ok(renamed)
    }

    /// The session of `from` goes on in the mailbox `to` of its folder, and brings along all that it has.
    /// Its old name leads there. Only for a mailbox whose session has ended, which the store cannot
    /// know: after a start of the node none is live yet.
    pub async fn take_over(
        &mut self,
        from: &SessionName,
        to: &SessionName,
    ) -> Result<Renamed, StoreError> {
        let now = self.now();
        if self.live.contains(to) {
            return Ok(Renamed::Taken);
        }
        let taken = whole(&mut self.connection, async |step| {
            let sql =
                "SELECT own.position, other.position FROM mailboxes AS own, mailboxes AS other
                WHERE own.name = ?1 AND other.name = ?2 AND other.folder = own.folder
                AND other.position <> own.position";
            let names = (from.to_string(), to.to_string());
            let mut rows = step.query(sql, names).await?;
            let Some(row) = rows.next().await? else {
                return Ok(Renamed::Taken);
            };
            let (own, other): (i64, i64) = (row.get(0)?, row.get(1)?);
            drop(rows);
            for sql in [
                "UPDATE mailboxes SET titled = '', (used_at, conversation, process, agent) =
                    (SELECT used_at, conversation, process, agent FROM mailboxes WHERE position = ?1)
                    WHERE position = ?2",
                "UPDATE inbox SET mailbox = ?2 WHERE mailbox = ?1",
                "UPDATE outbox SET from_mailbox = ?2 WHERE from_mailbox = ?1",
                "UPDATE forwards SET mailbox = ?2 WHERE mailbox = ?1",
            ] {
                step.execute(sql, (own, other)).await?;
            }
            let sql = "DELETE FROM mailboxes WHERE position = ?1";
            step.execute(sql, (own,)).await?;
            forward(step, now, from, other).await?;
            renaming(step, now, from, to).await?;
            Ok(Renamed::Done)
        })
        .await?;
        if taken == Renamed::Done && self.live.remove(from) {
            self.live.insert(to.clone());
        }
        Ok(taken)
    }

    /// Which process the last session of the mailbox `name` was, if that is known.
    pub async fn process_of(&self, name: &SessionName) -> Result<Option<String>, StoreError> {
        let sql = "SELECT process FROM mailboxes WHERE position = ?1";
        let Some(mailbox) = self.leads_to(name).await? else {
            return Ok(None);
        };
        let mut rows = self.connection.query(sql, (mailbox,)).await?;
        match rows.next().await? {
            Some(row) => Ok(row.get(0)?),
            None => Ok(None),
        }
    }

    /// The process of each mailbox, where it is known.
    pub async fn processes(&self) -> Result<Vec<(SessionName, String)>, StoreError> {
        let sql = "SELECT name, process FROM mailboxes WHERE process IS NOT NULL";
        let mut rows = self.connection.query(sql, ()).await?;
        let mut processes = Vec::new();
        while let Some(row) = rows.next().await? {
            processes.push((parsed(row.get(0)?)?, row.get(1)?));
        }
        Ok(processes)
    }
}

/// Names that a session gets without asking for one.
impl Store {
    /// Names the mailbox after the title of its session, unless somebody chose its name. The new name, if
    /// it changed. It never gets a name that another mailbox has, also of a closed session: that may
    /// come back for its mail.
    pub async fn entitle(
        &mut self,
        own: &SessionName,
        title: &str,
    ) -> Result<Option<SessionName>, StoreError> {
        let Some(wanted) = title_name(title, 1) else {
            return Ok(None);
        };
        let now = self.now();
        let named = whole(&mut self.connection, async |step| {
            let sql = "SELECT folder, titled FROM mailboxes WHERE name = ?1";
            let mut rows = step.query(sql, (own.to_string(),)).await?;
            let Some(row) = rows.next().await? else {
                return Ok(None);
            };
            let (folder, titled): (Vec<u8>, Option<String>) = (row.get(0)?, row.get(1)?);
            drop(rows);
            let is_given = match &titled {
                None => is_default(Path::new(OsStr::from_bytes(&folder)), own),
                Some(titled) => !titled.is_empty(),
            };
            // `front-2` stays that when `front` ends.
            if !is_given || titled.is_some_and(|titled| titled == wanted.as_str()) {
                return Ok(None);
            }
            for name in (1..=TITLED).map_while(|number| title_name(title, number)) {
                if change(step, now, own, &name, wanted.as_str()).await? == Renamed::Done {
                    return Ok((name != *own).then_some(name));
                }
            }
            Ok(None)
        })
        .await?;
        if let Some(name) = &named
            && self.live.remove(own)
        {
            self.live.insert(name.clone());
        }
        Ok(named)
    }
}

/// How many mailboxes may be named after the same title. The next one keeps its name.
const TITLED: u32 = 100;

/// The name for a session with this title, and what to try after it if others have that: `-2`, `-3`.
/// `None` if nothing in it can be in a name, or if a reader could take it for somebody else.
pub fn title_name(title: &str, number: u32) -> Option<SessionName> {
    // More than a name can hold. It may be a whole book.
    let title: String = title.chars().take(1000).collect();
    let allowed = |c: char| c.is_ascii_alphanumeric() || matches!(c, '_' | '.');
    let words = title.split(|c| !allowed(c)).filter(|word| !word.is_empty());
    let plain = words.collect::<Vec<_>>().join("-").to_ascii_lowercase();
    let plain = plain.trim_start_matches(|c: char| !c.is_ascii_alphanumeric());
    let name = numbered(plain, number)?;
    (!name.passes_for_another()).then_some(name)
}

/// In `titled`.
const CHOSEN: &str = "";

async fn change(
    step: &Connection,
    now: i64,
    from: &SessionName,
    to: &SessionName,
    titled: &str,
) -> Result<Renamed, StoreError> {
    let Some(mailbox) = named(step, from).await? else {
        return Ok(Renamed::Unknown);
    };
    // It may take back a name that it had.
    let owner = resolve(step, now, to).await?;
    if from != to
        && (owner.is_some_and(|owner| owner != mailbox)
            || signs(step, now, to, Some(mailbox)).await?)
    {
        return Ok(Renamed::Taken);
    }
    let sql = "UPDATE mailboxes SET name = ?2, titled = ?3 WHERE position = ?1";
    step.execute(sql, (mailbox, to.to_string(), titled)).await?;
    if from != to {
        let sql = "DELETE FROM forwards WHERE name = ?1";
        step.execute(sql, (to.to_string(),)).await?;
        forward(step, now, from, mailbox).await?;
        renaming(step, now, from, to).await?;
    }
    Ok(Renamed::Done)
}

async fn renaming(
    step: &Connection,
    now: i64,
    from: &SessionName,
    to: &SessionName,
) -> Result<(), StoreError> {
    let names = Subject {
        from: from.to_string(),
        to: to.to_string(),
        ..Subject::default()
    };
    history::add(step, now, "renamed", "", vec![names]).await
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
    numbered(&plain, number).expect("only characters of a name are left")
}

/// Cut where it would be too long.
fn numbered(plain: &str, number: u32) -> Option<SessionName> {
    let end = match number {
        1 => String::new(),
        number => format!("-{number}"),
    };
    let start = &plain[..plain.len().min(NAME_MAX - end.len())];
    if start.is_empty() {
        return None;
    }
    format!("{start}{end}").parse().ok()
}
