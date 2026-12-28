//! The files that messages take along. To read and to copy them takes long, and everybody waits for the node's loop. So
//! it is done beside that, one thing at a time.
//!
//! One rule holds it together: a message with files that a mailbox has can only be there when its files are whole and in
//! their place. So they are put there first, then the store keeps the message, and only then they are settled. What
//! is not settled is looked at again when the node starts.

use std::collections::{HashMap, HashSet, VecDeque};
use std::io::{self, Read};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime};

use bark_files::{Fault, Folder, FolderId, Found, Received, Refusal, Rules, Seen, Whole};
use bark_proto::{MachineKey, Message, MessageId, SentFile, SessionAddress};
use bark_store::{Kept, Store, StoreError};
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use tokio::time::timeout;

use crate::log::log;
use crate::node::Sending;
use crate::shown::said as as_text;
use crate::{Config, Folders, FromFolder, LeftOut, Reply};

/// Of names that an agent is shown, in one answer.
const NAMES: usize = 20;
const NAMES_BYTES: usize = 4096;

/// How long the node waits at its end for what is being done.
const LAST: Duration = Duration::from_secs(5);

const ANOTHER_FOLDER: &str = "the folder that this session works in is another one than when bark's tools were \
    started in it, or that cannot be told. Ask your user to reconnect bark's MCP server in this session";

const NAMES_CHANGED: &str =
    "one of the names leads somewhere else since the files were copied. Send it again";

/// What a session sends with files. It waits for the answer.
pub struct ToSend {
    /// The connection of the session.
    pub number: u64,
    pub to: Vec<(SessionAddress, MessageId)>,
    pub what: Sending,
    pub from: FromFolder,
    pub reply: oneshot::Sender<Reply>,
}

impl ToSend {
    pub fn ids(&self) -> Vec<MessageId> {
        self.to.iter().map(|(_, id)| *id).collect()
    }
}

/// The files of a message that is not sent yet, once for each that it goes to.
pub struct Copies {
    pub files: Vec<SentFile>,
    pub left_out: LeftOut,
    whole: HashMap<MessageId, Whole>,
}

impl Copies {
    /// Puts those of these messages in their place. The store has to keep the messages next. If one cannot be put
    /// there, the others may be.
    pub fn place(&mut self, messages: impl Iterator<Item = MessageId>) -> Result<(), String> {
        for id in messages {
            let whole = self.whole.remove(&id).ok_or(NAMES_CHANGED)?;
            whole.place().map_err(|why| said(&why))?;
        }
        Ok(())
    }
}

enum Job {
    Copy(Box<ToSend>, SystemTime),
    /// Each with whether the store keeps the message.
    Settle(Vec<(MessageId, bool)>),
    Look,
    Delete(Vec<MessageId>),
}

pub enum Done {
    Copied(Box<ToSend>, Result<Copies, String>),
    /// The messages that have files here.
    Seen {
        /// In their place, and not one that has something half too.
        arrived: Vec<MessageId>,
        /// Of this machine itself, and not settled.
        left: Vec<MessageId>,
    },
    Settled,
}

pub struct Files {
    worker: Result<Worker, Fault>,
    waiting: VecDeque<Job>,
    running: Option<JoinHandle<Done>>,
}

/// What each job needs.
#[derive(Clone)]
struct Worker {
    received: Arc<Received>,
    own: MachineKey,
    rules: Rules,
    leave_free: u64,
    /// The node ends.
    stops: Arc<AtomicBool>,
}

impl Files {
    /// Without a place for files the node runs, and says so to whoever sends some. Nothing else uses them yet, so
    /// what is not settled is put right here.
    pub async fn open(
        folders: &Folders,
        config: &Config,
        own: MachineKey,
        store: &Store,
    ) -> Result<Self, StoreError> {
        let mut rules = Rules {
            own: vec![
                folders.config.clone(),
                folders.data.clone(),
                folders.runtime.clone(),
            ],
            ..Rules::default()
        };
        rules.limits.bytes = config.files_max_bytes;
        let received = Received::open(&folders.files(), &folders.half_files());
        let worker = match received {
            Ok(received) => {
                repair(&received, &own, store).await?;
                Ok(Worker {
                    received: Arc::new(received),
                    own,
                    rules,
                    leave_free: config.files_leave_free,
                    stops: Arc::default(),
                })
            }
            Err(why) => {
                log(&format!("no message can have files: {why}"));
                Err(why.fault())
            }
        };
        Ok(Self {
            worker,
            waiting: VecDeque::new(),
            running: None,
        })
    }

    /// Reads and copies what a session sends. Until then its message is over.
    pub fn copy(&mut self, send: ToSend, until: SystemTime) {
        match &self.worker {
            Ok(_) => self.add(Job::Copy(Box::new(send), until)),
            Err(why) => {
                let why = format!("bark has no place for files: {why}");
                let _ = send.reply.send(Reply::Rejected(why));
            }
        }
    }

    /// Before all others: until then nobody else can take the files of these.
    pub fn settle(&mut self, messages: Vec<(MessageId, bool)>) {
        if !messages.is_empty() {
            self.waiting.push_front(Job::Settle(messages));
            self.go_on();
        }
    }

    /// Looks which files there are.
    pub fn look(&mut self) {
        // The one before may still wait.
        if !self.waiting.iter().any(|job| matches!(job, Job::Look)) {
            self.add(Job::Look);
        }
    }

    pub fn delete(&mut self, messages: Vec<MessageId>) {
        if !messages.is_empty() {
            self.add(Job::Delete(messages));
        }
    }

    fn add(&mut self, job: Job) {
        self.waiting.push_back(job);
        self.go_on();
    }

    /// Begins with the next one, unless something is being done.
    pub fn go_on(&mut self) {
        let Ok(worker) = &self.worker else {
            return self.waiting.clear();
        };
        if self.running.is_none()
            && let Some(job) = self.waiting.pop_front()
        {
            let worker = worker.clone();
            self.running = Some(tokio::task::spawn_blocking(move || worker.does(job)));
        }
    }

    /// Ready when something is done. Then `go_on` has to be called, after whoever hears of it has added what comes next.
    pub async fn next(&mut self) -> Done {
        let Some(running) = &mut self.running else {
            return std::future::pending().await;
        };
        let done = running.await;
        self.running = None;
        done.unwrap_or_else(|error| {
            // Not what it says: that could quote a name.
            let how = if error.is_panic() {
                "a panic"
            } else {
                "a stop"
            };
            log(&format!("the work on files broke off: {how}"));
            Done::Settled
        })
    }

    /// Nothing of this node may touch the files when the next one begins.
    pub async fn end(self) {
        if let (Ok(worker), Some(running)) = (&self.worker, self.running) {
            worker.stops.store(true, Ordering::Relaxed);
            let _ = timeout(LAST, running).await;
        }
    }
}

impl Worker {
    fn does(&self, job: Job) -> Done {
        match job {
            Job::Copy(send, until) => {
                let copies = self.copies(&send, until);
                return Done::Copied(send, copies.map_err(|why| why.0));
            }
            Job::Settle(messages) => {
                for (id, is_kept) in messages {
                    let settled = match is_kept {
                        true => self.received.settled(&self.own, &id),
                        false => dropped(&self.received, &self.own, &id),
                    };
                    tell(settled);
                }
            }
            Job::Look => match self.seen() {
                Ok(seen) => return seen,
                Err(why) => tell(Err(why)),
            },
            Job::Delete(messages) => {
                for id in messages {
                    tell(self.received.remove(&id));
                }
            }
        }
        Done::Settled
    }

    fn copies(&self, send: &ToSend, until: SystemTime) -> Result<Copies, Why> {
        let goes_on = || !self.stops.load(Ordering::Relaxed) && !send.reply.is_closed();
        let folder = Folder::open(Path::new(&send.from.folder), self.rules.clone())?;
        // Asked of the open one: at its path there may be another by now. When a folder was deleted, a new one may have its
        // number, and that cannot be told here.
        let is = send.from.is.map(|(disk, number)| FolderId { disk, number });
        if is != Some(folder.id()?) {
            return Err(ANOTHER_FOLDER.into());
        }
        let walked = folder.walk(&send.from.paths)?;
        // All copies have to find room, before the first file is read.
        let ids = send.ids();
        let bytes = walked.files.iter().map(|file| file.bytes);
        let bytes = bytes.fold(0_u64, u64::saturating_add);
        let copies = u64::try_from(ids.len()).unwrap_or(u64::MAX);
        self.received
            .has_room(bytes.saturating_mul(copies), self.leave_free)?;
        let mut found = Vec::new();
        for Seen { name, bytes } in &walked.files {
            if !goes_on() {
                return Err(STOPPED.into());
            }
            let hash = folder.hash(&Seen {
                name: name.clone(),
                bytes: *bytes,
            })?;
            found.push(Found {
                name: name.clone(),
                bytes: *bytes,
                hash,
            });
        }
        let mut whole = HashMap::new();
        for id in &ids {
            let (found, limits) = (found.clone(), &self.rules.limits);
            let begun = self
                .received
                .begin(&self.own, id, found, limits, self.leave_free, until);
            let mut taking = begun?;
            for seen in &walked.files {
                let file = folder.read(seen)?;
                taking.put(&seen.name, WhileWanted(file, goes_on))?;
            }
            whole.insert(*id, taking.whole()?);
        }
        let files = found.into_iter().map(|file| SentFile {
            name: file.name.as_str().to_owned(),
            bytes: file.bytes,
            hash: file.hash.into(),
        });
        Ok(Copies {
            files: files.collect(),
            left_out: few(&walked.left_out),
            whole,
        })
    }

    fn seen(&self) -> Result<Done, Refusal> {
        // First these: a message that is put in its place meanwhile is then in neither.
        let mut arrived = self.received.arrived()?;
        let halves = self.received.halves()?;
        let half: HashSet<_> = halves.iter().map(|half| half.id).collect();
        arrived.retain(|id| !half.contains(id));
        let left = halves.iter().filter(|half| half.from == self.own);
        Ok(Done::Seen {
            arrived,
            left: left.map(|half| half.id).collect(),
        })
    }
}

/// Why nothing is sent, for the agent. It may name a file, so it goes into no log.
struct Why(String);

const STOPPED: &str = "the node ends";

impl From<Refusal> for Why {
    fn from(why: Refusal) -> Self {
        Self(said(&why))
    }
}

impl From<&str> for Why {
    fn from(why: &str) -> Self {
        Self(why.into())
    }
}

/// Ends in the middle of a large file when nobody waits for it any more.
struct WhileWanted<R, F>(R, F);

impl<R: Read, F: Fn() -> bool> Read for WhileWanted<R, F> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        match (self.1)() {
            true => self.0.read(buffer),
            false => Err(io::Error::other(STOPPED)),
        }
    }
}

/// What a node that was killed has left: each message of this machine that was not settled.
///
/// This looks only at what this machine sent itself.
async fn repair(received: &Received, own: &MachineKey, store: &Store) -> Result<(), StoreError> {
    let halves = received.halves().unwrap_or_else(|why| {
        tell(Err(why));
        Vec::new()
    });
    let arrived = received.arrived().unwrap_or_else(|why| {
        tell(Err(why));
        Vec::new()
    });
    for half in halves.iter().filter(|half| half.from == *own) {
        let id = &half.id;
        tell(match store.kept(own, own, *id).await? {
            Kept::No => dropped(received, own, id),
            Kept::Ended => received.settled(own, id),
            // They were whole when they were put there.
            Kept::Waits(_) if arrived.contains(id) => received.settled(own, id),
            Kept::Waits(files) => {
                // The power was lost before the disk had that. Whatever comes of it, the message is there.
                tell(put_back(received, own, id, &files));
                received.settled(own, id)
            }
        });
    }
    Ok(())
}

fn put_back(
    received: &Received,
    own: &MachineKey,
    id: &MessageId,
    files: &[SentFile],
) -> Result<(), Refusal> {
    let found = files.iter().map(|file| {
        Ok(Found {
            name: file.name.parse().map_err(Fault::Name)?,
            bytes: file.bytes,
            hash: *file.hash.as_bytes(),
        })
    });
    let found = found.collect::<Result<Vec<_>, Fault>>()?;
    // It was sent, so it kept the limits of that time.
    let limits = bark_files::Limits {
        bytes: u64::MAX,
        ..bark_files::Limits::default()
    };
    let now = SystemTime::now();
    let taking = received.begin(own, id, found, &limits, 0, now)?;
    taking.whole()?.place().map(drop)
}

/// The store does not keep the message.
fn dropped(received: &Received, own: &MachineKey, id: &MessageId) -> Result<(), Refusal> {
    received.back(own, id)?;
    received.forget(own, id)
}

fn tell(done: Result<(), Refusal>) {
    if let Err(why) = done {
        log(&format!("the files of a message: {why}"));
    }
}

/// Whether a message, or one that it passes on, has files.
pub fn has_any(message: &Message) -> bool {
    message.chain().any(|it| !it.files.is_empty())
}

fn said(why: &Refusal) -> String {
    let fault = match why.fault() {
        // It was read twice, and was not the same.
        Fault::Different => Fault::Changed,
        fault => fault,
    };
    match why.at() {
        Some(at) => format!("{}: {fault}", as_text(at, true)),
        None => fault.to_string(),
    }
}

/// As many as an agent is shown.
fn few(names: &[String]) -> LeftOut {
    let mut bytes = 0_usize;
    let shown = names.iter().take(NAMES).map(|name| as_text(name, true));
    let shown = shown.take_while(|name| {
        bytes = bytes.saturating_add(name.len());
        bytes <= NAMES_BYTES
    });
    let names_shown: Vec<_> = shown.collect();
    LeftOut {
        more: names.len() - names_shown.len(),
        names: names_shown,
    }
}
