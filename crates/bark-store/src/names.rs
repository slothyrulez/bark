use std::collections::HashSet;
use std::ffi::OsStr;
use std::num::NonZeroU32;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::time::Duration;

use bark_proto::{
    AgentName, MachineKey, MailboxId, MessageId, NAME_MAX, Origin, Renamed, SessionName,
};
use turso::Connection;

use crate::closing::{closed_as, opened};
use crate::history::{self, Subject};
use crate::store::whole;
use crate::values::{count, first, milliseconds, parsed, unreadable};
use crate::{Store, StoreError};

/// How long an old name leads to the new one.
pub const FORWARDED: Duration = Duration::from_secs(7 * 24 * 60 * 60);

/// A session that comes for its mailbox.
#[derive(Default)]
pub struct Comer<'a> {
    /// The mailbox it had, by any name that leads there.
    pub before: Option<&'a SessionName>,
    /// What it goes on with, if its program tells.
    pub conversation: Option<&'a str>,
    /// It is for that conversation and no other. So no hook knows a newer one, and if its window had several mailboxes, those
    /// can be of other sessions in it.
    pub is_certain: bool,
    /// Mailboxes that are not free: their sessions run, and are only not back yet.
    pub held: &'a [SessionName],
    /// Mailboxes that the same window had last. It may start another MCP server at any time.
    pub own: &'a [SessionName],
    /// It said which mailbox it had, and that is not to be found. So it was in its window before, and may not know
    /// its newest conversation: the window counts first. But if that had several, any of them could be that of
    /// another agent.
    pub is_lost: bool,
    /// Whoever holds the mailbox from the same step on: the node may die right after it.
    pub process: Option<&'a str>,
    /// Stands for a process that does not run: for who had a mailbox that the window leaves.
    pub ended: Option<&'a str>,
    /// The agent program that it says it is. The mailbox has that from the same step on too, also when it says
    /// none.
    pub agent: Option<&'a AgentName>,
}

/// A mailbox that nobody uses now.
struct Free {
    /// Then it has no name: another one may have that by now.
    is_closed: bool,
    position: i64,
    name: SessionName,
    used_at: i64,
    conversation: Option<String>,
    agent: Option<String>,
    /// Whether it is that of some conversation.
    is_owned: bool,
    /// Whether a hook has named one.
    is_confirmed: bool,
}

impl Comer<'_> {
    /// Whether the same window had this mailbox last. One window has one agent program, but may not have said
    /// yet which.
    fn was_in(&self, last: &Free) -> bool {
        let differ = |(own, its): (&AgentName, &String)| own.as_str() != its;
        let is_its = !last.is_closed && self.own.contains(&last.name);
        is_its && !self.agent.zip(last.agent.as_ref()).is_some_and(differ)
    }

    /// Of the free ones, the one that its window had. Of several, the one where it had this conversation, or
    /// else the last one.
    fn of_window<'a>(&self, free: &'a [&'a Free]) -> Option<&'a &'a Free> {
        let is_same = |it: &Free| it.conversation.as_deref() == self.conversation;
        let its = || free.iter().filter(|it| self.was_in(it));
        let is_any = !self.is_lost && !self.is_certain;
        let is_clear = self.before.is_none() && (is_any || its().count() == 1);
        its()
            .filter(|_| is_clear)
            .max_by_key(|it| (is_same(it), it.used_at))
    }

    /// Whether it gets the mailbox of a session that ended, because nothing tells the two apart. Only for
    /// programs that never name a conversation: the next session of the same one, in the same folder. A
    /// chosen name says whose mail it gets.
    fn follows(&self, folder: &Path, last: &Free) -> bool {
        self.conversation.is_none()
            && last.conversation.is_none()
            && !last.is_owned
            && last.agent.as_deref() == self.agent.map(AgentName::as_str)
            && is_default(folder, &last.name)
    }
}

/// Who has which mailbox. A mailbox outlives its session, and belongs to that session and to the folder
/// where it started. After a start of the node no session is live until it comes back.
impl Store {
    /// Gives a session a mailbox of its folder that says nothing about itself but the one it had `before`.
    pub async fn enter(
        &mut self,
        folder: &Path,
        before: Option<&SessionName>,
    ) -> Result<SessionName, StoreError> {
        let comer = Comer {
            before,
            ..Comer::default()
        };
        self.enter_as(folder, &comer).await
    }

    /// Gives a session its mailbox: the one it had before, or that of its conversation, or the one that its
    /// window had. If none of these is free it gets a new one. It never gets that of another session, but for
    /// those that nobody can tell apart.
    pub async fn enter_as(
        &mut self,
        folder: &Path,
        comer: &Comer<'_>,
    ) -> Result<SessionName, StoreError> {
        let (now, live) = (self.now(), &self.live);
        let agent = comer.agent.map(AgentName::as_str);
        let key = folder.as_os_str().as_bytes().to_vec();
        let name = whole(&mut self.connection, async |step| {
            // It may have been renamed just before the node stopped, so by its old name too.
            let had = match comer.before {
                Some(name) => mailbox_as(step, now, name).await?,
                None => None,
            };
            let its = match comer.conversation {
                Some(conversation) => owned(step, &key, conversation).await?,
                None => None,
            };
            let is_in_use =
                |it: &Free| live.contains(&it.name) || comer.held.contains(&it.name);
            let all = all_in(step, &key).await?;
            let free: Vec<_> = all.iter().filter(|it| it.is_closed || !is_in_use(it)).collect();
            let at = |position: Option<i64>| free.iter().find(|it| Some(it.position) == position);
            let is_back = at(had);
            let of_conversation = at(its);
            let of_window = comer.of_window(&free);
            // It says what it was started with. The hooks of its window may have told a newer one since, and moved
            // it to the mailbox of that.
            let by_hook = of_window.filter(|its| its.is_confirmed);
            let knows_newer = match comer.is_certain {
                // Its own is in use. As long as the one that it is in does not say this conversation, a hook brings it home later.
                true => of_conversation.is_none() && is_back.is_some(),
                false => is_back.or(by_hook).is_some() || comer.is_lost && of_window.is_some(),
            };
            let own = match comer {
                // An older node may have given it that of another session.
                Comer { is_certain: true, .. } => of_conversation.or(is_back).or(of_window),
                Comer { is_lost: true, .. } => of_window.or(of_conversation),
                _ => is_back.or(by_hook).or(of_conversation).or(of_window),
            };
            let mailbox = own.or_else(|| free.iter().find(|it| comer.follows(folder, it)));
            let (position, name) = match mailbox {
                Some(Free { position, name, is_closed, .. }) => {
                    let name = match is_closed {
                        true => opened(step, now, *position).await?,
                        false => name.clone(),
                    };
                    // The title was that of the session before, and so were its start and what it had to hear.
                    let sql = "UPDATE mailboxes SET process = ?2, agent = ?3, used_at = ?4,
                        titled = CASE WHEN ?5 THEN titled END, unheard = CASE WHEN ?5 THEN unheard ELSE 0 END,
                        came_at = CASE WHEN ?5 THEN came_at ELSE ?4 END
                        WHERE position = ?1";
                    let is_own = i64::from(own.is_some());
                    let values = (*position, comer.process, agent, now, is_own);
                    step.execute(sql, values).await?;
                    (*position, name)
                }
                None => new_in(step, now, folder, comer, &all).await?,
            };
            // Its window has another server for each conversation, and goes on with one that had a mailbox. Nobody
            // of the window comes back for those that it had, only whoever goes on with a conversation of theirs.
            let is_its_own = comer.own.contains(&name);
            if of_conversation.is_some() && is_back.is_none() && !comer.is_lost && !is_its_own {
                for left in comer.own {
                    let sql = "UPDATE mailboxes SET process = ?2 WHERE name = ?1";
                    step.execute(sql, (left.to_string(), comer.ended)).await?;
                }
            }
            if let Some(conversation) = comer.conversation {
                if !knows_newer {
                    says_now(step, position, conversation).await?;
                }
                if its.is_none() {
                    own_it(step, position, conversation, false).await?;
                }
            }
            Ok(name)
        })
        .await?;
        self.live.insert(name.clone());
        Ok(name)
    }

    /// The mailbox of this folder whose session had this conversation. It may be closed.
    pub async fn mailbox_of(
        &self,
        folder: &Path,
        conversation: &str,
    ) -> Result<Option<i64>, StoreError> {
        let folder = folder.as_os_str().as_bytes().to_vec();
        owned(&self.connection, &folder, conversation).await
    }

    /// The open mailbox of this folder that is that of this conversation, unless its session has gone on with another
    /// one since.
    pub async fn is_with(
        &self,
        folder: &Path,
        conversation: &str,
    ) -> Result<Option<SessionName>, StoreError> {
        let sql = "SELECT name FROM mailboxes WHERE conversation = ?1
            AND position = (SELECT mailbox FROM owners WHERE conversation = ?1 AND folder = ?2)";
        let row = (conversation, folder.as_os_str().as_bytes().to_vec());
        let mut rows = self.connection.query(sql, row).await?;
        let row = rows.next().await?;
        row.map(|row| parsed(row.get(0)?)).transpose()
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
                if let Some(mailbox) = named(step, left).await? {
                    // What stays in the other process is another session from now on.
                    disown(step, mailbox).await?;
                    own_it(step, mailbox, conversation, false).await?;
                }
            }
            Ok(())
        })
        .await?;
        if let Some(left) = left {
            self.is_left(left);
        }
        Ok(())
    }

    /// Whether this is the newest conversation of the mailbox. Whoever enters may say an older one.
    pub async fn is_now(&self, name: &SessionName, conversation: &str) -> Result<bool, StoreError> {
        let sql = "SELECT 1 FROM mailboxes WHERE name = ?1 AND conversation = ?2";
        let row = (name.to_string(), conversation);
        let mut rows = self.connection.query(sql, row).await?;
        Ok(rows.next().await?.is_some())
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

    /// A hook of the session in this mailbox has named the conversation that it entered with. So somebody may
    /// come back with that.
    pub async fn confirms(
        &mut self,
        name: &SessionName,
        conversation: &str,
    ) -> Result<(), StoreError> {
        let sql = "UPDATE owners SET confirmed = 1 WHERE conversation = ?2
            AND mailbox = (SELECT position FROM mailboxes WHERE name = ?1)";
        let row = (name.to_string(), conversation);
        self.connection.execute(sql, row).await?;
        Ok(())
    }

    /// The session in this mailbox goes on with another conversation. If that has a mailbox in this folder
    /// that is free, the session goes there, and the answer is its name, which may be the same. Otherwise it stays.
    ///
    /// What it leaves waits for the conversation from before. If no hook has ever named that one, nobody comes
    /// back with it, and everything goes along. `ended` stands for a process that does not run. `hears` if whoever
    /// asks tells the session. Otherwise `named_anew` does.
    pub async fn goes_on(
        &mut self,
        own: &SessionName,
        conversation: &str,
        held: &[SessionName],
        ended: &str,
        hears: bool,
    ) -> Result<Option<SessionName>, StoreError> {
        let (now, live) = (self.now(), &self.live);
        let went = whole(&mut self.connection, async |step| {
            let sql = "SELECT position, folder, used_at, process, agent FROM mailboxes WHERE name = ?1";
            let mut rows = step.query(sql, (own.to_string(),)).await?;
            let Some(row) = rows.next().await? else {
                return Ok(None);
            };
            let (mailbox, folder): (i64, Vec<u8>) = (row.get(0)?, row.get(1)?);
            let used_at: i64 = row.get(2)?;
            let (process, agent): (Option<String>, Option<String>) = (row.get(3)?, row.get(4)?);
            drop(rows);
            let its = owned(step, &folder, conversation).await?;
            let Some(other) = its.filter(|its| *its != mailbox) else {
                says_now(step, mailbox, conversation).await?;
                own_it(step, mailbox, conversation, true).await?;
                return Ok(None);
            };
            // A closed one has no name, and is nobody's.
            let is_in_use = |name: &SessionName| live.contains(name) || held.contains(name);
            if name_of(step, other).await?.as_ref().is_some_and(is_in_use) {
                says_now(step, mailbox, conversation).await?;
                return Ok(None);
            }
            let sql = "SELECT 1 FROM owners WHERE mailbox = ?1 AND confirmed = 1";
            let stays = first(step.query(sql, (mailbox,)).await?).await?.is_some();
            let is_known = is_known(step, mailbox, own).await?;
            let sql = "SELECT 1 FROM inbox WHERE mailbox = ?1
                UNION ALL SELECT 1 FROM outbox WHERE from_mailbox = ?1
                UNION ALL SELECT 1 FROM forwards WHERE mailbox = ?1 LIMIT 1";
            let is_used = first(step.query(sql, (mailbox,)).await?).await?.is_some();
            if stays {
                let sql = "UPDATE mailboxes SET process = ?2, used_at = ?3 WHERE position = ?1";
                step.execute(sql, (mailbox, ended, now)).await?;
            } else {
                pour(step, mailbox, other).await?;
            }
            // Not before: the one that it leaves may have got the name of this one when that was closed.
            let name = opened(step, now, other).await?;
            let is_new = name != *own;
            let sql = "UPDATE mailboxes
                SET conversation = ?2, unheard = ?3, used_at = ?4, process = ?5, agent = ?6 WHERE position = ?1";
            let unheard = if !hears && is_new { MOVED } else { HEARD };
            let row = (other, conversation, unheard, used_at, process, agent);
            step.execute(sql, row).await?;
            own_it(step, other, conversation, true).await?;
            // If it was not used, nobody needs its name any more, and the next session can have it.
            if !stays && is_used && is_new {
                if is_known {
                    forward(step, now, own, other).await?;
                }
                renaming(step, now, own, &name).await?;
            }
            Ok(Some(name))
        })
        .await?;
        if let Some(name) = &went
            && self.live.remove(own)
        {
            self.live.insert(name.clone());
        }
        Ok(went)
    }

    /// Another session goes on in this mailbox. Until that has entered nobody is there.
    pub fn is_left(&mut self, name: &SessionName) {
        self.live.remove(name);
    }

    /// The session is gone. Its mailbox keeps its messages, and waits for it.
    pub async fn leave(&mut self, name: &SessionName) -> Result<(), StoreError> {
        self.live.remove(name);
        touch(&self.connection, name, self.now()).await
    }

    /// The mailbox that a name leads to, also one that it had before. `None` if there is none. Two names
    /// may lead to one mailbox. Where a message goes, `goes_to` says.
    pub async fn leads_to(&self, name: &SessionName) -> Result<Option<i64>, StoreError> {
        resolve(&self.connection, self.now(), name).await
    }

    /// The mailbox that gets a message from machine `by` to this name, which may answer another one.
    pub async fn goes_to(
        &self,
        name: &SessionName,
        by: &MachineKey,
        in_reply_to: Option<MessageId>,
    ) -> Result<Option<i64>, StoreError> {
        recipient(&self.connection, self.now(), name, by, in_reply_to).await
    }

    /// The mailbox that a session means which had this name: the one that the name leads to, or else the last one
    /// that closed with it.
    pub async fn last_as(&self, name: &SessionName) -> Result<Option<i64>, StoreError> {
        mailbox_as(&self.connection, self.now(), name).await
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

    /// The mailbox that has this name now. `None` if there is none, also if the name only leads to one.
    pub async fn id_of(&self, name: &SessionName) -> Result<Option<MailboxId>, StoreError> {
        let sql = "SELECT id FROM mailboxes WHERE name = ?1";
        let mut rows = self.connection.query(sql, (name.to_string(),)).await?;
        let row = rows.next().await?;
        row.map(|row| parsed(row.get(0)?)).transpose()
    }

    /// Every mailbox by name.
    pub async fn with_ids(&self) -> Result<Vec<(SessionName, MailboxId)>, StoreError> {
        let sql = "SELECT name, id FROM mailboxes ORDER BY name";
        let mut rows = self.connection.query(sql, ()).await?;
        let mut mailboxes = Vec::new();
        while let Some(row) = rows.next().await? {
            mailboxes.push((parsed(row.get(0)?)?, parsed(row.get(1)?)?));
        }
        Ok(mailboxes)
    }

    /// The folder of each mailbox that bark named after it, by name. Nobody chose that name, and no title gave it.
    pub async fn origins(&self) -> Result<Vec<(SessionName, Origin)>, StoreError> {
        let sql = "SELECT name, folder, came_at FROM mailboxes WHERE titled IS NULL ORDER BY name";
        let mut rows = self.connection.query(sql, ()).await?;
        let mut origins = Vec::new();
        while let Some(row) = rows.next().await? {
            let (name, folder): (SessionName, Vec<u8>) = (parsed(row.get(0)?)?, row.get(1)?);
            let folder = Path::new(OsStr::from_bytes(&folder));
            if !is_default(folder, &name) {
                continue;
            }
            let came_at = row.get::<Option<i64>>(2)?;
            let folder = folder.to_string_lossy().into_owned();
            let came_at = came_at.and_then(|at| at.try_into().ok());
            origins.push((name, Origin { folder, came_at }));
        }
        Ok(origins)
    }

    /// Mail to the old name arrives here for 7 more days, unless somebody takes that name.
    pub async fn rename(
        &mut self,
        from: &SessionName,
        to: &SessionName,
    ) -> Result<Renamed, StoreError> {
        let now = self.now();
        let renamed = whole(&mut self.connection, async |step| {
            change(step, now, from, to, CHOSEN, true).await
        })
        .await?;
        if renamed == Renamed::Done && self.live.remove(from) {
            self.live.insert(to.clone());
        }
        Ok(renamed)
    }

    /// The session of `from` gets the name `to`, and what waits in that mailbox if it is of the same folder. It stays who
    /// it is: the id is its own. The mailbox of another folder keeps what it has, under another name. Only for one whose
    /// session has ended, which the store cannot know: after a start of the node none is live yet.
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
            let (own, other) = match (named(step, from).await?, named(step, to).await?) {
                (Some(own), Some(other)) if own != other => (own, other),
                _ => return Ok(Renamed::Taken),
            };
            if !are_side_by_side(step, own, other).await? {
                gives_up(step, now, other, to).await?;
                return change(step, now, from, to, CHOSEN, true).await;
            }
            let is_known = is_known(step, own, from).await?;
            let sql = "UPDATE mailboxes SET titled = '', unheard = 0,
                (used_at, came_at, conversation, process, agent, id) =
                (SELECT used_at, came_at, conversation, process, agent, id FROM mailboxes WHERE position = ?1)
                WHERE position = ?2";
            step.execute(sql, (own, other)).await?;
            // It is no longer that of whoever had it.
            disown(step, other).await?;
            pour(step, own, other).await?;
            if is_known {
                forward(step, now, from, other).await?;
            }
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
        let sql = "SELECT process FROM mailboxes WHERE position = ?1
            UNION ALL SELECT process FROM closed WHERE position = ?1";
        let Some(mailbox) = self.last_as(name).await? else {
            return Ok(None);
        };
        let mut rows = self.connection.query(sql, (mailbox,)).await?;
        match rows.next().await? {
            Some(row) => Ok(row.get(0)?),
            None => Ok(None),
        }
    }

    /// The mailboxes that no connected session has, and who had each last, where that is known.
    pub async fn absent(&self) -> Result<Vec<(SessionName, Option<String>)>, StoreError> {
        let sql = "SELECT name, process FROM mailboxes";
        let mut rows = self.connection.query(sql, ()).await?;
        let mut absent = Vec::new();
        while let Some(row) = rows.next().await? {
            let name = parsed(row.get(0)?)?;
            if !self.live.contains(&name) {
                absent.push((name, row.get(1)?));
            }
        }
        Ok(absent)
    }

    /// Another process than [`Self::processes`] says.
    pub async fn is_held_by(&self, name: &SessionName, process: &str) -> Result<(), StoreError> {
        let sql = "UPDATE mailboxes SET process = ?2 WHERE name = ?1";
        self.connection
            .execute(sql, (name.to_string(), process))
            .await?;
        Ok(())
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
    ///
    /// `hears` if whoever asks tells the session. Then the answer is also a name that did not change now, if the
    /// session has not heard it yet. Otherwise `named_anew` tells it.
    pub async fn entitle(
        &mut self,
        own: &SessionName,
        title: &str,
        hears: bool,
    ) -> Result<Option<SessionName>, StoreError> {
        let Some(wanted) = title_name(title, 1) else {
            return Ok(None);
        };
        let now = self.now();
        let named = whole(&mut self.connection, async |step| {
            let sql = "SELECT folder, titled, unheard FROM mailboxes WHERE name = ?1";
            let mut rows = step.query(sql, (own.to_string(),)).await?;
            let Some(row) = rows.next().await? else {
                return Ok(None);
            };
            let (folder, titled): (Vec<u8>, Option<String>) = (row.get(0)?, row.get(1)?);
            let is_unheard = row.get::<i64>(2)? != HEARD;
            drop(rows);
            let is_given = match &titled {
                None => is_default(Path::new(OsStr::from_bytes(&folder)), own),
                Some(titled) => !titled.is_empty(),
            };
            if !is_given {
                return Ok(None);
            }
            // `front-2` stays that when `front` ends.
            if titled.is_some_and(|titled| titled == wanted.as_str()) {
                if !(hears && is_unheard) {
                    return Ok(None);
                }
                let sql = "UPDATE mailboxes SET unheard = ?2 WHERE name = ?1";
                step.execute(sql, (own.to_string(), HEARD)).await?;
                return Ok(Some(own.clone()));
            }
            for name in (1..=TITLED).map_while(|number| title_name(title, number)) {
                let is_new = name != *own;
                if change(step, now, own, &name, wanted.as_str(), hears).await? == Renamed::Done {
                    return Ok((is_new || hears && is_unheard).then_some(name));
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

/// The mailbox of a folder that is that of this conversation. It may be closed.
async fn owned(
    connection: &Connection,
    folder: &[u8],
    conversation: &str,
) -> Result<Option<i64>, StoreError> {
    let sql = "SELECT mailbox FROM owners WHERE conversation = ?1 AND folder = ?2";
    first(connection.query(sql, (conversation, folder)).await?).await
}

/// From now on the mailbox is that of this conversation too, unless another one of its folder is. `confirmed` if a
/// hook has named it.
async fn own_it(
    step: &Connection,
    mailbox: i64,
    conversation: &str,
    confirmed: bool,
) -> Result<(), StoreError> {
    let sql = "INSERT INTO owners (conversation, folder, mailbox, confirmed)
        SELECT ?1, folder, position, ?3 FROM mailboxes WHERE position = ?2
        ON CONFLICT (conversation, folder) DO UPDATE SET confirmed = max(confirmed, ?3) WHERE mailbox = ?2";
    step.execute(sql, (conversation, mailbox, i64::from(confirmed)))
        .await?;
    Ok(())
}

async fn disown(step: &Connection, mailbox: i64) -> Result<(), StoreError> {
    let sql = "DELETE FROM owners WHERE mailbox = ?1";
    step.execute(sql, (mailbox,)).await?;
    Ok(())
}

async fn says_now(step: &Connection, mailbox: i64, conversation: &str) -> Result<(), StoreError> {
    let sql = "UPDATE mailboxes SET conversation = ?2 WHERE position = ?1";
    step.execute(sql, (mailbox, conversation)).await?;
    Ok(())
}

/// All that is in one mailbox goes to the other, and the empty one goes away.
async fn pour(step: &Connection, from: i64, to: i64) -> Result<(), StoreError> {
    for sql in [
        "UPDATE inbox SET mailbox = ?2 WHERE mailbox = ?1",
        "UPDATE outbox SET from_mailbox = ?2 WHERE from_mailbox = ?1",
        "UPDATE forwards SET mailbox = ?2 WHERE mailbox = ?1",
        "UPDATE owners SET mailbox = ?2 WHERE mailbox = ?1",
    ] {
        step.execute(sql, (from, to)).await?;
    }
    let sql = "DELETE FROM mailboxes WHERE position = ?1";
    step.execute(sql, (from,)).await?;
    Ok(())
}

/// The mailboxes of a folder, the oldest first. Then the closed ones, the last one first.
async fn all_in(step: &Connection, folder: &[u8]) -> Result<Vec<Free>, StoreError> {
    let mut all = Vec::new();
    for (table, order, is_closed) in [
        ("mailboxes", "position", false),
        ("closed", "used_at DESC, position DESC", true),
    ] {
        let sql = format!(
            "SELECT position, name, used_at, conversation, agent,
                EXISTS (SELECT 1 FROM owners WHERE mailbox = position),
                EXISTS (SELECT 1 FROM owners WHERE mailbox = position AND confirmed = 1)
            FROM {table} WHERE folder = ?1 ORDER BY {order}"
        );
        let mut rows = step.query(&sql, (folder,)).await?;
        while let Some(row) = rows.next().await? {
            all.push(Free {
                is_closed,
                position: row.get(0)?,
                name: parsed(row.get(1)?)?,
                used_at: row.get(2)?,
                conversation: row.get(3)?,
                agent: row.get(4)?,
                is_owned: row.get::<i64>(5)? != 0,
                is_confirmed: row.get::<i64>(6)? != 0,
            });
        }
    }
    Ok(all)
}

/// A new mailbox under the first default name that is free.
async fn new_in(
    step: &Connection,
    now: i64,
    folder: &Path,
    comer: &Comer<'_>,
    all: &[Free],
) -> Result<(i64, SessionName), StoreError> {
    // Many may wait for their sessions, and each question takes its time.
    let open = all.iter().filter(|it| !it.is_closed);
    let taken: HashSet<_> = open.map(|it| &it.name).collect();
    let name = free_name(step, now, folder, &taken).await?;
    // It hears only of pairings that come after it.
    let sql =
        "INSERT INTO mailboxes (name, folder, used_at, came_at, process, agent, id, pairings_seen)
        VALUES (?1, ?2, ?3, ?3, ?4, ?5, ?6, (SELECT last FROM history_ends))";
    leads_nowhere(step, &name).await?;
    let folder = folder.as_os_str().as_bytes().to_vec();
    let agent = comer.agent.map(AgentName::as_str);
    let id = MailboxId::random().to_string();
    let values = (name.to_string(), folder, now, comer.process, agent, id);
    step.execute(sql, values).await?;
    let mailbox = named(step, &name).await?.ok_or_else(unreadable)?;
    Ok((mailbox, name))
}

async fn mailbox_as(
    connection: &Connection,
    now: i64,
    name: &SessionName,
) -> Result<Option<i64>, StoreError> {
    match resolve(connection, now, name).await? {
        None => closed_as(connection, now, name, i64::MIN).await,
        open => Ok(open),
    }
}

/// Whether bark may give the name to this mailbox, or to a new one. Not one that leads to another: who did not ask for it
/// would get the mail of that. The mailbox may take back one that it had.
pub async fn may_have(
    step: &Connection,
    now: i64,
    own: Option<i64>,
    name: &SessionName,
) -> Result<bool, StoreError> {
    let owner = resolve(step, now, name).await?;
    Ok(owner.is_none() || owner == own)
}

/// The first default name of a folder that nobody has. `taken` are some that somebody has.
pub async fn free_name(
    step: &Connection,
    now: i64,
    folder: &Path,
    taken: &HashSet<&SessionName>,
) -> Result<SessionName, StoreError> {
    let mut number = 1;
    loop {
        let name = default_name(folder, number);
        if !taken.contains(&name) && may_have(step, now, None, &name).await? {
            return Ok(name);
        }
        number += 1;
    }
}

/// Whether these are two mailboxes of one folder.
async fn are_side_by_side(step: &Connection, one: i64, other: i64) -> Result<bool, StoreError> {
    let sql = "SELECT count(DISTINCT folder) FROM mailboxes WHERE position IN (?1, ?2)";
    Ok(count(step, sql, (one, other)).await? == 1)
}

/// The mailbox leaves its name to somebody else, and gets the next default one. Its session hears that if it comes back.
async fn gives_up(
    step: &Connection,
    now: i64,
    mailbox: i64,
    had: &SessionName,
) -> Result<(), StoreError> {
    let sql = "SELECT folder FROM mailboxes WHERE position = ?1";
    let mut rows = step.query(sql, (mailbox,)).await?;
    let folder: Vec<u8> = rows.next().await?.ok_or_else(unreadable)?.get(0)?;
    drop(rows);
    let folder = Path::new(OsStr::from_bytes(&folder));
    let name = free_name(step, now, folder, &HashSet::new()).await?;
    leads_nowhere(step, &name).await?;
    let sql = "UPDATE mailboxes SET name = ?2, titled = NULL, unheard = ?3 WHERE position = ?1";
    step.execute(sql, (mailbox, name.to_string(), MOVED))
        .await?;
    renaming(step, now, had, &name).await
}

/// In `titled`.
const CHOSEN: &str = "";

/// In `unheard`: the session knows the name of its mailbox.
pub const HEARD: i64 = 0;
/// It is in another mailbox than it knows, or that opened with another name.
pub const MOVED: i64 = 1;
/// The mailbox got a new name after the title of the session, and nobody could tell it so.
pub const TRIED: i64 = 2;
/// The same, with a name that it had before.
pub const TAKEN_BACK: i64 = 3;

/// Whether anybody may know the mailbox by its name. One that was only tried leads nowhere when the next one comes: the user
/// may have named the wrong session, and the right one is to get it. Whoever saw it in a list in between, and writes to it
/// later, hears that nobody has it.
async fn is_known(step: &Connection, mailbox: i64, name: &SessionName) -> Result<bool, StoreError> {
    let sql = "SELECT 1 FROM mailboxes WHERE position = ?1 AND unheard <> ?3
        UNION ALL SELECT 1 FROM inbox WHERE mailbox = ?1 AND to_session = ?2
        UNION ALL SELECT 1 FROM outbox WHERE from_mailbox = ?1 AND from_session = ?2 LIMIT 1";
    let row = (mailbox, name.to_string(), TRIED);
    Ok(first(step.query(sql, row).await?).await?.is_some())
}

/// `hears` if whoever asks says the name to the session.
async fn change(
    step: &Connection,
    now: i64,
    from: &SessionName,
    to: &SessionName,
    titled: &str,
    hears: bool,
) -> Result<Renamed, StoreError> {
    let Some(mailbox) = named(step, from).await? else {
        return Ok(Renamed::Unknown);
    };
    // Whoever asks for a name gets it, unless somebody has it.
    let is_free = match titled {
        CHOSEN => named(step, to).await?.is_none(),
        _ => may_have(step, now, Some(mailbox), to).await?,
    };
    if from != to && !is_free {
        return Ok(Renamed::Taken);
    }
    let unheard = if hears {
        Some(HEARD)
    } else if from == to {
        None
    } else if resolve(step, now, to).await? == Some(mailbox) {
        Some(TAKEN_BACK)
    } else {
        Some(TRIED)
    };
    let is_known = is_known(step, mailbox, from).await?;
    let sql = "UPDATE mailboxes SET name = ?2, titled = ?3, unheard = coalesce(?4, unheard)
        WHERE position = ?1";
    let row = (mailbox, to.to_string(), titled, unheard);
    step.execute(sql, row).await?;
    if from != to {
        leads_nowhere(step, to).await?;
        if is_known {
            forward(step, now, from, mailbox).await?;
        }
        renaming(step, now, from, to).await?;
    }
    Ok(Renamed::Done)
}

pub async fn renaming(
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

/// Not as an old name any more. Whoever gets a name has it last, also after giving it back.
pub async fn leads_nowhere(step: &Connection, name: &SessionName) -> Result<(), StoreError> {
    let sql = "DELETE FROM forwards WHERE name = ?1";
    step.execute(sql, (name.to_string(),)).await?;
    Ok(())
}

/// Mail to this name goes to that mailbox for some days.
async fn forward(
    step: &Connection,
    now: i64,
    name: &SessionName,
    mailbox: i64,
) -> Result<(), StoreError> {
    // An old one may have run out, and is not swept yet.
    leads_nowhere(step, name).await?;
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

pub async fn name_of(
    connection: &Connection,
    mailbox: i64,
) -> Result<Option<SessionName>, StoreError> {
    let sql = "SELECT name FROM mailboxes WHERE position = ?1";
    let mut rows = connection.query(sql, (mailbox,)).await?;
    let row = rows.next().await?;
    row.map(|row| parsed(row.get(0)?)).transpose()
}

/// The mailbox that a name leads to, which may be an old one of it. Where a message goes, `recipient` says.
async fn resolve(
    connection: &Connection,
    now: i64,
    name: &SessionName,
) -> Result<Option<i64>, StoreError> {
    let sql = "SELECT position FROM mailboxes WHERE name = ?1
        UNION ALL SELECT position FROM forwards JOIN mailboxes ON position = mailbox
            WHERE forwards.name = ?1 AND until > ?2";
    first(connection.query(sql, (name.to_string(), now)).await?).await
}

/// The mailbox that gets a message from machine `by` to this name. An answer goes to the one that asked,
/// whatever that is called now, also if it is closed, and whether or not the question has ended. It has to be from
/// the machine that was asked, or one that learnt an id could choose a mailbox with it. And it has to bear the
/// name that asked: somebody else may be told what the answer is.
pub async fn recipient(
    connection: &Connection,
    now: i64,
    name: &SessionName,
    by: &MachineKey,
    in_reply_to: Option<MessageId>,
) -> Result<Option<i64>, StoreError> {
    if let Some(question) = in_reply_to {
        let sql = "SELECT from_mailbox FROM outbox
            WHERE id = ?1 AND to_machine = ?2 AND from_session = ?3 AND from_mailbox IS NOT NULL";
        let row = (question.to_string(), by.to_string(), name.to_string());
        let asked: Option<i64> = first(connection.query(sql, row).await?).await?;
        if let Some(asked) = asked {
            let sql = "SELECT position FROM mailboxes WHERE position = ?1
                UNION ALL SELECT position FROM closed WHERE position = ?1";
            // If it is gone, nobody gets the answer: who has the name now has asked nothing.
            return first(connection.query(sql, (asked,)).await?).await;
        }
    }
    if let Some(open) = resolve(connection, now, name).await? {
        return Ok(Some(open));
    }
    // As long as an old name leads on: whoever wrote to a session yesterday finds it, also if somebody stopped it.
    closed_as(connection, now, name, now - milliseconds(FORWARDED)).await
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
        name_of(&self.connection, mailbox).await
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
