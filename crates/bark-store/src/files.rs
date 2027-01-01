//! The files that messages take along lie beside the database. It says which of them somebody still needs.

use std::collections::HashSet;
use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt as _;
use std::path::PathBuf;
use std::time::Duration;

use bark_proto::{MachineKey, Message, MessageId, SentFile};
use turso::Connection;

use crate::values::{from_json, milliseconds, parsed, unreadable};
use crate::{Store, StoreError};

/// Whether a message is here, for whoever has its files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Kept {
    No,
    /// It waits in a mailbox, or for room in one, and has these.
    Waits(Vec<SentFile>),
    /// It was acknowledged, or ran out of time, or was refused.
    Ended,
}

/// The folder that a session works in, as its tools found it at their start. Another one may lie at its path later.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FilesFrom {
    pub folder: PathBuf,
    pub disk: u64,
    pub number: u64,
}

impl FilesFrom {
    /// Two numbers, and then the path as the system has it, which need not be text.
    pub(crate) fn to_bytes(&self) -> Vec<u8> {
        let numbers = [self.disk, self.number].into_iter();
        let mut bytes: Vec<u8> = numbers.flat_map(u64::to_be_bytes).collect();
        bytes.extend_from_slice(self.folder.as_os_str().as_bytes());
        bytes
    }

    fn from_bytes(bytes: &[u8]) -> Option<Self> {
        let (disk, rest) = bytes.split_first_chunk()?;
        let (number, folder) = rest.split_first_chunk()?;
        Some(Self {
            folder: OsStr::from_bytes(folder).into(),
            disk: u64::from_be_bytes(*disk),
            number: u64::from_be_bytes(*number),
        })
    }
}

/// What a machine gets that asks for the files of a message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ToGive {
    /// There is no such message for it.
    Nothing,
    /// That one has ended, or that machine has it.
    Over,
    Files {
        files: Vec<SentFile>,
        from: FilesFrom,
        /// How long the message still lives.
        expires_in: Duration,
    },
}

impl Store {
    /// The files that wait for machine `to` in this message.
    pub async fn to_give(&self, to: &MachineKey, id: MessageId) -> Result<ToGive, StoreError> {
        let sql = "SELECT message, files_from, expires_at FROM outbox
            WHERE id = ?1 AND to_machine = ?2 AND here = 0";
        let row = (id.to_string(), to.to_string());
        let mut rows = self.connection.query(sql, row).await?;
        let Some(row) = rows.next().await? else {
            return Ok(ToGive::Nothing);
        };
        let left = u64::try_from(row.get::<i64>(2)? - self.now()).unwrap_or(0);
        let message = row.get::<Option<String>>(0)?;
        let (Some(message), 1..) = (message, left) else {
            return Ok(ToGive::Over);
        };
        let Some(from) = row.get::<Option<Vec<u8>>>(1)? else {
            return Ok(ToGive::Nothing);
        };
        Ok(ToGive::Files {
            files: from_json(message)?.files,
            from: FilesFrom::from_bytes(&from).ok_or_else(unreadable)?,
            expires_in: Duration::from_millis(left),
        })
    }

    /// What there is of a message from machine `by` to this one, `own`.
    pub async fn kept(
        &self,
        own: &MachineKey,
        by: &MachineKey,
        id: MessageId,
    ) -> Result<Kept, StoreError> {
        let sql = "SELECT message FROM inbox WHERE id = ?1 AND from_machine = ?2";
        let kept = kept(&self.connection, sql, id, by).await?;
        if kept != Kept::No || by != own {
            return Ok(kept);
        }
        // Whoever wrote it is told how it ends from there. It has no mailbox yet.
        let sql = "SELECT message FROM outbox WHERE id = ?1 AND to_machine = ?2";
        self::kept(&self.connection, sql, id, own).await
    }

    /// The messages to this machine, `own`, whose files somebody may still read: those that wait, and those that ended
    /// in a mailbox less than this time ago.
    pub async fn needs_files(
        &self,
        own: &MachineKey,
        after_the_end: Duration,
    ) -> Result<HashSet<MessageId>, StoreError> {
        let since = self.now() - milliseconds(after_the_end);
        let sql = "SELECT id FROM inbox WHERE ended_at IS NULL OR ended_at > ?1
            UNION ALL SELECT id FROM outbox WHERE ended_at IS NULL AND to_machine = ?2";
        let mut rows = self.connection.query(sql, (since, own.to_string())).await?;
        let mut all = HashSet::new();
        while let Some(row) = rows.next().await? {
            all.insert(parsed(row.get(0)?)?);
        }
        Ok(all)
    }

    /// The messages from another machine whose files somebody may still read, as [`Store::needs_files`].
    pub async fn needs_files_of(
        &self,
        by: &MachineKey,
        after_the_end: Duration,
    ) -> Result<Vec<MessageId>, StoreError> {
        let since = self.now() - milliseconds(after_the_end);
        let sql =
            "SELECT id FROM inbox WHERE from_machine = ?1 AND (ended_at IS NULL OR ended_at > ?2)";
        let mut rows = self.connection.query(sql, (by.to_string(), since)).await?;
        let mut all = Vec::new();
        while let Some(row) = rows.next().await? {
            all.push(parsed(row.get(0)?)?);
        }
        Ok(all)
    }
}

/// About how long the list of files of a message is, with those of what it passes on. The files themselves do not count.
pub fn listed(message: &Message) -> usize {
    /// The hash and the size, as they are written.
    const REST: usize = 120;
    let files = message.chain().flat_map(|it| &it.files);
    files.map(|file| file.name.len() + REST).sum()
}

async fn kept(
    connection: &Connection,
    sql: &str,
    id: MessageId,
    machine: &MachineKey,
) -> Result<Kept, StoreError> {
    let row = (id.to_string(), machine.to_string());
    let mut rows = connection.query(sql, row).await?;
    Ok(match rows.next().await? {
        None => Kept::No,
        Some(row) => match row.get::<Option<String>>(0)? {
            Some(json) => Kept::Waits(from_json(json)?.files),
            None => Kept::Ended,
        },
    })
}
