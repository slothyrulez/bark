use std::collections::HashSet;
use std::fs::{self, OpenOptions, Permissions};
use std::io::{self, ErrorKind};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use bark_proto::{EXPIRY_MAX, SessionName, TEXT_MAX};
use turso::transaction::{DropBehavior, Transaction, TransactionBehavior};
use turso::{Builder, Connection, EncryptionOpts};

use crate::machines::INVITED;
use crate::mailbox::expire_received;
use crate::names::{FORWARDED, touch};
use crate::outbox::expire_queued;
use crate::values::{count, milliseconds};
use crate::{StoreKey, history, mailbox};

/// Each runs once, in this order, whole or not at all. The database's `user_version` counts them.
/// Never change one that was released: add another.
const MIGRATIONS: &[&str] = &[
    "CREATE TABLE outbox (
    position INTEGER PRIMARY KEY AUTOINCREMENT,
    id TEXT NOT NULL UNIQUE,
    from_session TEXT NOT NULL,
    -- The mailbox to tell how it ended.
    from_mailbox INTEGER,
    to_machine TEXT NOT NULL,
    to_session TEXT NOT NULL,
    state TEXT NOT NULL,
    -- Times are in milliseconds since 1970, by this machine's clock.
    expires_at INTEGER NOT NULL,
    ended_at INTEGER,
    -- Why it was refused.
    reason TEXT,
    queued_at INTEGER NOT NULL,
    -- The last time it was refused only for now, and why.
    held_at INTEGER,
    held_for TEXT,
    delivered_at INTEGER,
    -- The length of its text, which outlives the text.
    bytes INTEGER NOT NULL,
    -- That it was refused or expired: 0 is not shown to its sender yet, 1 shown in the answer to
    -- `send`, 3 listed, 2 known.
    notice INTEGER NOT NULL DEFAULT 0,
    -- What is offered first. A message whose mailbox was full goes behind all others.
    turn INTEGER NOT NULL,
    -- Deleted as soon as the other side has it, or it ends.
    message TEXT
);
CREATE INDEX outbox_turn ON outbox (turn);
-- `position` stands for the mailbox in the other tables, because its name may change and be used again.
CREATE TABLE mailboxes (
    position INTEGER PRIMARY KEY AUTOINCREMENT,
    name TEXT NOT NULL UNIQUE,
    folder BLOB NOT NULL,
    -- When it last had a session. For one that has a session now, when the node last looked.
    used_at INTEGER NOT NULL
);
CREATE TABLE forwards (
    name TEXT NOT NULL UNIQUE,
    mailbox INTEGER NOT NULL,
    until INTEGER NOT NULL
);
CREATE TABLE inbox (
    position INTEGER PRIMARY KEY AUTOINCREMENT,
    from_machine TEXT NOT NULL,
    id TEXT NOT NULL,
    -- Where it is. The message may name an old name of it.
    mailbox INTEGER NOT NULL,
    state TEXT NOT NULL,
    announced INTEGER NOT NULL DEFAULT 0,
    seen INTEGER NOT NULL DEFAULT 0,
    expires_at INTEGER NOT NULL,
    ended_at INTEGER,
    from_session TEXT NOT NULL,
    to_session TEXT NOT NULL,
    arrived_at INTEGER NOT NULL,
    -- The first time.
    listed_at INTEGER,
    bytes INTEGER NOT NULL,
    -- Whether the sender's machine knows how it ended.
    confirmed INTEGER NOT NULL DEFAULT 0,
    -- Deleted when the message ends. The row stays, to know a repeat.
    message TEXT,
    UNIQUE (from_machine, id)
)",
    // Of the message, whose text may be deleted before it is answered.
    "ALTER TABLE inbox ADD COLUMN depth INTEGER NOT NULL DEFAULT 0",
    // What all copies of one broadcast have in common.
    "ALTER TABLE outbox ADD COLUMN broadcast TEXT",
    // Whether it is for this machine. All were, before there were any others.
    "ALTER TABLE outbox ADD COLUMN here INTEGER NOT NULL DEFAULT 1;
CREATE TABLE history (
    -- 1, 2, 3 and so on, without gaps.
    position INTEGER PRIMARY KEY,
    at INTEGER NOT NULL,
    kind TEXT NOT NULL,
    -- What a row does not have is empty.
    reason TEXT NOT NULL,
    id TEXT NOT NULL,
    way TEXT NOT NULL,
    machine TEXT NOT NULL,
    from_session TEXT NOT NULL,
    to_session TEXT NOT NULL,
    -- Of all of the above.
    digest BLOB NOT NULL,
    -- Of the hash in the row before and this digest.
    hash BLOB NOT NULL
);
-- One row: the last row that was dropped from the history, and the last one that was written.
CREATE TABLE history_ends (
    one INTEGER PRIMARY KEY,
    cut INTEGER NOT NULL,
    cut_at INTEGER NOT NULL,
    cut_hash BLOB NOT NULL,
    last INTEGER NOT NULL,
    last_hash BLOB NOT NULL
);
INSERT INTO history_ends VALUES (1, 0, 0, zeroblob(32), 0, zeroblob(32))",
    // `machine` is what a machine's messages are signed with, and `link` its key on the link.
    "CREATE TABLE machines (
    machine TEXT NOT NULL UNIQUE,
    link BLOB NOT NULL UNIQUE,
    label TEXT NOT NULL UNIQUE,
    address TEXT NOT NULL,
    since INTEGER NOT NULL
);
-- At most one row.
CREATE TABLE invite (
    one INTEGER PRIMARY KEY,
    label TEXT NOT NULL,
    -- Only its hash.
    secret BLOB NOT NULL,
    until INTEGER NOT NULL,
    -- Who used it.
    machine TEXT,
    link BLOB
)",
    // Most rows are done and stay for weeks. Each of these holds only the rows that still matter to
    // somebody, so it is small. Turso uses one only for a statement with the same condition in the same
    // words, so not with a parameter in it.
    "CREATE INDEX inbox_waiting ON inbox (mailbox) WHERE ended_at IS NULL;
CREATE INDEX inbox_receipts ON inbox (from_machine) WHERE ended_at IS NOT NULL AND confirmed = 0;
-- With all that is asked of a queue, so that nobody has to look up its rows.
CREATE INDEX outbox_queued ON outbox (to_machine, from_mailbox, to_session, expires_at, held_for)
    WHERE state = 'queued';
CREATE INDEX outbox_notices ON outbox (from_mailbox)
    WHERE (state = 'refused' OR state = 'expired' AND broadcast IS NULL) AND notice <> 2",
    // The last step about a pairing that a mailbox was shown. One from before hears of them all once.
    "ALTER TABLE mailboxes ADD COLUMN pairings_seen INTEGER NOT NULL DEFAULT 0;
CREATE INDEX history_pairings ON history (position) WHERE kind IN ('paired', 'unpaired')",
    // The conversation that its last session had.
    "ALTER TABLE mailboxes ADD COLUMN conversation TEXT",
    // Of the message, whose text is deleted long before the row is. Only this id stays.
    "ALTER TABLE outbox ADD COLUMN in_reply_to TEXT;
ALTER TABLE inbox ADD COLUMN in_reply_to TEXT",
    // Its last session. Without it nobody can tell whether that has ended.
    "ALTER TABLE mailboxes ADD COLUMN process TEXT",
    // Where its name comes from. NULL: from its folder, or an older bark did not say. Empty: somebody
    // chose it. Otherwise from the title of its session, which makes this name.
    "ALTER TABLE mailboxes ADD COLUMN titled TEXT",
    // Without the copies of a broadcast that were refused.
    "DROP INDEX outbox_notices;
CREATE INDEX outbox_notices ON outbox (from_mailbox)
    WHERE (state = 'refused' OR state = 'expired') AND broadcast IS NULL AND notice <> 2",
    // Each conversation that ever came, because it can move away from its window only once. An older bark
    // knew only those that still have a mailbox. They stay for good: a few bytes each, and nothing says when
    // the last window of one is closed.
    "CREATE TABLE conversations (id TEXT PRIMARY KEY);
INSERT INTO conversations SELECT DISTINCT conversation FROM mailboxes WHERE conversation IS NOT NULL",
    // Which agent program its last session was, in bark's own word for it. NULL: it did not say, or an older
    // bark did not ask.
    "ALTER TABLE mailboxes ADD COLUMN agent TEXT",
    // The last step of a message that is not there any more, or 0. An older bark went by the time that a message ended,
    // and forgot some before their steps, when the clock was wrong. A check lets those pass.
    "ALTER TABLE history_ends ADD COLUMN gap INTEGER NOT NULL DEFAULT 0;
UPDATE history_ends SET gap = coalesce((
    SELECT max(position) FROM history WHERE position < 1152921504606846976 AND (
        way = 'sent' AND NOT EXISTS (
            SELECT 1 FROM outbox WHERE outbox.id = history.id AND to_machine = machine)
        OR way = 'received' AND NOT EXISTS (
            SELECT 1 FROM inbox WHERE inbox.id = history.id AND from_machine = machine)
    )), 0)",
    // Whose each mailbox is: that of the session that had these conversations. `mailboxes.conversation` is only
    // what its last session said: a second session may say the same. Then the one used last has it.
    "CREATE TABLE owners (
    conversation TEXT NOT NULL,
    -- That of the mailbox.
    folder BLOB NOT NULL,
    mailbox INTEGER NOT NULL,
    -- Whether a hook has named it too. An MCP server may be told one that nobody has. Of those from before only
    -- pi says its own, and it has no hook.
    confirmed INTEGER NOT NULL DEFAULT 0,
    UNIQUE (conversation, folder)
);
CREATE INDEX owners_mailbox ON owners (mailbox);
INSERT OR IGNORE INTO owners SELECT conversation, folder, position, agent IS NOT 'pi' FROM mailboxes
    WHERE conversation IS NOT NULL ORDER BY used_at DESC, position DESC",
    // Mailboxes whose session has ended and that had nothing left. Their rows move here, so their names are free.
    // Messages and `owners` still name them by their number.
    "CREATE TABLE closed (
    position INTEGER PRIMARY KEY,
    -- The one that it had.
    name TEXT NOT NULL,
    folder BLOB NOT NULL,
    used_at INTEGER NOT NULL,
    pairings_seen INTEGER NOT NULL,
    conversation TEXT,
    process TEXT,
    titled TEXT,
    agent TEXT,
    unheard INTEGER NOT NULL
);
CREATE INDEX closed_name ON closed (name, used_at);
-- 1 if its session does not know yet that this is its name.
ALTER TABLE mailboxes ADD COLUMN unheard INTEGER NOT NULL DEFAULT 0;
CREATE INDEX outbox_open ON outbox (from_mailbox) WHERE ended_at IS NULL",
    // What a mailbox is known by on every machine. `position` stands for it only in here.
    "ALTER TABLE mailboxes ADD COLUMN id TEXT;
ALTER TABLE closed ADD COLUMN id TEXT;
UPDATE mailboxes SET id = uuid7_str();
UPDATE closed SET id = uuid7_str()",
    // For a message with files to another machine: the folder that they are read from when that machine fetches them.
    // Emptied together with `message`.
    "ALTER TABLE outbox ADD COLUMN files_from BLOB;
CREATE INDEX outbox_files ON outbox (to_machine) WHERE files_from IS NOT NULL",
    // When its session came first. NULL if that was before this was noted.
    "ALTER TABLE mailboxes ADD COLUMN came_at INTEGER;
ALTER TABLE closed ADD COLUMN came_at INTEGER",
];

/// How long the ids, names and times of a message stay after it has ended.
pub(crate) const KEPT: Duration = EXPIRY_MAX;

/// How long a mailbox waits for a session.
const ABANDONED: Duration = Duration::from_secs(30 * 24 * 60 * 60);

/// How often it is noted that a mailbox still has a session. If the node ends, however it does, the mailbox waits up to
/// that much less.
const NOTED: Duration = Duration::from_secs(60 * 60);

/// Where the store gets the time from.
type Clock = Box<dyn Fn() -> SystemTime + Send + Sync>;

/// Every message this machine holds, in one encrypted database of two files.
pub struct Store {
    pub(crate) connection: Connection,
    clock: Clock,
    /// The mailboxes whose session is connected now.
    pub(crate) live: HashSet<SessionName>,
    /// A look at a mailbox ended received messages by their time.
    pub(crate) ended: bool,
    log: PathBuf,
    /// The last time that a sweep emptied the log, it worked. What was written since is in it again.
    emptied: bool,
    /// What sessions have heard of and could not be marked so, as on a full disk. Nobody is told of these again.
    pub(crate) unmarked: Vec<i64>,
}

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("the key does not fit the database, or the file is damaged")]
    WrongKey,
    #[error("one of the database's two files is missing")]
    Incomplete,
    #[error("the database is from a newer bark (version {found}, this one knows {known})")]
    Newer { found: i64, known: i64 },
    #[error("a text has at most {TEXT_MAX} bytes")]
    TooLong,
    /// Asked again from the same mailbox, it is found with [`Store::fate`].
    #[error("the id was used for another message")]
    IdUsed,
    #[error("cannot open the database: {0}")]
    Io(#[from] io::Error),
    #[error("the database failed: {0}")]
    Failed(String),
}

/// Turso's errors stay inside this crate.
impl From<turso::Error> for StoreError {
    fn from(error: turso::Error) -> Self {
        let text = error.to_string();
        // It has no error of its own for this. A test notices if the words change.
        if text.starts_with("Decryption failed") {
            return Self::WrongKey;
        }
        Self::Failed(text)
    }
}

impl Store {
    /// Opens the database, or makes a new one if there is no file.
    pub async fn open(path: &Path, key: &StoreKey) -> Result<Self, StoreError> {
        Self::open_with(path, key, MIGRATIONS).await
    }

    /// For the tests of the migrations themselves.
    #[doc(hidden)]
    pub async fn open_with(
        path: &Path,
        key: &StoreKey,
        migrations: &[&str],
    ) -> Result<Self, StoreError> {
        let name = path.to_str().ok_or_else(|| {
            io::Error::new(ErrorKind::InvalidInput, "the path is not valid Unicode")
        })?;
        prepare_files(path)?;

        let options = EncryptionOpts {
            cipher: "aes256gcm".into(),
            hexkey: key.to_hex(),
        };
        let builder = Builder::new_local(name)
            .experimental_encryption(true)
            .with_encryption(options);
        let database = builder.build().await?;
        let mut connection = database.connect()?;
        // Otherwise it sorts in files that are not encrypted, in a folder that everyone can read.
        connection.execute("PRAGMA temp_store = MEMORY", ()).await?;
        migrate(&mut connection, migrations).await?;
        Ok(Self {
            connection,
            clock: Box::new(SystemTime::now),
            live: HashSet::new(),
            ended: false,
            log: log_of(path),
            emptied: false,
            unmarked: Vec::new(),
        })
    }

    /// For the tests that start from an older database.
    #[doc(hidden)]
    pub fn migrations() -> &'static [&'static str] {
        MIGRATIONS
    }

    /// The same store with another clock, so that tests need not wait.
    pub fn with_clock(mut self, clock: impl Fn() -> SystemTime + Send + Sync + 'static) -> Self {
        self.clock = Box::new(clock);
        self
    }

    /// Whether received messages ended by their time since it was last asked, other than by
    /// [`Store::sweep`]. Their senders wait to hear it.
    pub fn ended_by_time(&mut self) -> bool {
        std::mem::take(&mut self.ended)
    }

    /// Milliseconds since 1970, by this machine's clock.
    pub(crate) fn now(&self) -> i64 {
        let since = (self.clock)().duration_since(SystemTime::UNIX_EPOCH);
        milliseconds(since.unwrap_or_default())
    }

    /// Ends the messages whose time ran out and the mailboxes nobody came back to, and forgets what
    /// ended 30 days ago. Empties the log. The node calls it now and then, and mostly there is nothing to do: then it
    /// writes nothing, and does not wait for the disk.
    pub async fn sweep(&mut self) -> Result<(), StoreError> {
        self.mark_heard().await?;
        let now = self.now();
        let step = Transaction::new(&mut self.connection, TransactionBehavior::Deferred).await?;
        let changed = tidy(&step, now, &self.live).await;
        // Most of its statements find nothing. To save that would take a sync all the same.
        let ends = match changed {
            Ok(false) => "ROLLBACK",
            _ => "COMMIT",
        };
        end(step, changed, ends).await?;
        // Older parts of the log still hold the texts that were deleted since it was last emptied, whoever did that.
        if !self.emptied || length(&self.log)? != Some(0) {
            self.emptied = false;
            checkpoint(&self.connection).await?;
            self.emptied = true;
        }
        Ok(())
    }

    /// Whether there is a database, or what is left of one.
    pub fn exists(path: &Path) -> io::Result<bool> {
        Ok(length(path)?.is_some() || length(&log_of(path))?.is_some())
    }

    /// Puts everything in the main file. Nothing is lost without it: the next start reads the log.
    pub async fn close(self) -> Result<(), StoreError> {
        checkpoint(&self.connection).await
    }
}

/// What a sweep does to the messages and mailboxes. Whether it changed anything.
async fn tidy(
    step: &Connection,
    now: i64,
    live: &HashSet<SessionName>,
) -> Result<bool, StoreError> {
    let changes = "SELECT total_changes()";
    let before = count(step, changes, ()).await?;
    let mut is_due = false;
    for name in live {
        let sql = "SELECT count(*) FROM mailboxes WHERE name = ?1 AND used_at <= ?2";
        let values = (name.to_string(), now - milliseconds(NOTED));
        is_due |= count(step, sql, values).await? > 0;
    }
    if is_due {
        // All of them, so that they are due together the next time.
        for name in live {
            touch(step, name, now).await?;
        }
    }
    // Times that this clock set while it was ahead. The history keeps them: it never changes.
    let longest = now + milliseconds(EXPIRY_MAX);
    for (table, column, latest) in [
        ("outbox", "expires_at", longest),
        ("outbox", "queued_at", now),
        ("outbox", "held_at", now),
        ("outbox", "delivered_at", now),
        ("outbox", "ended_at", now),
        ("inbox", "expires_at", longest),
        ("inbox", "arrived_at", now),
        ("inbox", "listed_at", now),
        ("inbox", "ended_at", now),
        ("mailboxes", "used_at", now),
        ("closed", "used_at", now),
        ("forwards", "until", now + milliseconds(FORWARDED)),
        ("machines", "since", now),
        ("invite", "until", now + milliseconds(INVITED)),
    ] {
        let sql = format!("UPDATE {table} SET {column} = ?1 WHERE {column} > ?1");
        step.execute(sql, (latest,)).await?;
    }
    expire_queued(step, now).await?;
    expire_received(step, now).await?;
    step.execute("DELETE FROM invite WHERE until <= ?1", (now,))
        .await?;
    mailbox::abandon(step, now, now - milliseconds(ABANDONED)).await?;
    let old = now - milliseconds(KEPT);
    history::cut(step, now, old).await?;
    history::forget(step, old).await?;
    Ok(count(step, changes, ()).await? > before)
}

/// The second file. Turso keeps what is new in it, and moves it to the main file now and then.
fn log_of(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push("-wal");
    name.into()
}

/// A new database needs private files: Turso would make them readable for everyone. With one file
/// missing, Turso would start an empty database or delete the other file.
fn prepare_files(path: &Path) -> Result<(), StoreError> {
    let log = log_of(path);
    match (length(path)?, length(&log)?) {
        (None, None) | (Some(0), None | Some(0)) => {
            make_private(path)?;
            make_private(&log)?;
            Ok(())
        }
        (Some(1..), Some(_)) => Ok(()),
        _ => Err(StoreError::Incomplete),
    }
}

fn length(path: &Path) -> io::Result<Option<u64>> {
    match fs::metadata(path) {
        Ok(metadata) => Ok(Some(metadata.len())),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

/// Also when it is there already.
fn make_private(path: &Path) -> io::Result<()> {
    let file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .open(path)?;
    file.set_permissions(Permissions::from_mode(0o600))
}

async fn checkpoint(connection: &Connection) -> Result<(), StoreError> {
    let mut rows = connection
        .query("PRAGMA wal_checkpoint(TRUNCATE)", ())
        .await?;
    let busy: Option<i64> = match rows.next().await? {
        Some(row) => Some(row.get(0)?),
        None => None,
    };
    match busy {
        Some(0) => Ok(()),
        _ => Err(StoreError::Failed(
            "the log could not be moved to the main file".into(),
        )),
    }
}

async fn version(connection: &Connection) -> Result<i64, StoreError> {
    let mut rows = connection.query("PRAGMA user_version", ()).await?;
    match rows.next().await? {
        Some(row) => Ok(row.get(0)?),
        None => Err(StoreError::Failed("the database has no version".into())),
    }
}

/// Saves everything `work` writes, or nothing.
///
/// Deferred: with a statement that could write, it becomes a transaction that writes, and Turso may sync the log at
/// the end of each of those, also when nothing was written. On a slow disk that takes long, so `work` looks first.
/// No other writer can come between the two: only the node opens the database, once, while it holds the lock of the
/// folder.
pub(crate) async fn whole<T>(
    connection: &mut Connection,
    work: impl AsyncFnOnce(&Connection) -> Result<T, StoreError>,
) -> Result<T, StoreError> {
    let step = Transaction::new(connection, TransactionBehavior::Deferred).await?;
    let result = work(&step).await;
    end(step, result, "COMMIT").await
}

/// Ends the transaction with this statement. If `result` is an error, nothing is saved.
async fn end<T>(
    mut step: Transaction<'_>,
    mut result: Result<T, StoreError>,
    ends: &str,
) -> Result<T, StoreError> {
    if result.is_ok()
        && let Err(error) = step.execute(ends, ()).await
    {
        result = Err(error.into());
    }
    // A failed write may have ended the transaction already. Turso would then try to roll back
    // before every later call, and each of them would fail.
    step.set_drop_behavior(DropBehavior::Ignore);
    if result.is_err() {
        let _ = step.execute("ROLLBACK", ()).await;
    }
    result
}

async fn migrate(connection: &mut Connection, migrations: &[&str]) -> Result<(), StoreError> {
    let known = migrations.len() as i64;
    let found = version(connection).await?;
    if found > known {
        return Err(StoreError::Newer { found, known });
    }
    for (migration, version) in migrations.iter().zip(1..).skip(found as usize) {
        whole(connection, async |step| {
            step.execute_batch(migration).await?;
            step.execute_batch(format!("PRAGMA user_version = {version}"))
                .await?;
            Ok(())
        })
        .await?;
    }
    // From here on the main file is a whole database by itself.
    checkpoint(connection).await
}
