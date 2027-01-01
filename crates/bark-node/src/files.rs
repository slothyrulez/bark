//! The files that messages take along. To read and to copy them takes long, and everybody waits for the node's loop. So
//! it is done beside that, one thing at a time.
//!
//! One rule holds it together: a message with files that a mailbox has can only be there when its files are whole and in
//! their place. So they are put there first, then the store keeps the message, and only then they are settled. What
//! is not settled is looked at again when the node starts.

use std::collections::{HashMap, HashSet, VecDeque};
use std::io::{self, Read};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError, Weak};
use std::time::{Duration, SystemTime};

use bark_files::{Fault, Folder, FolderId, Found, Half, Received, Refusal, Rules, Whole};
use bark_proto::{MachineKey, Message, MessageId, SentFile, SessionAddress};
use bark_store::{FilesFrom, Kept, Store, StoreError};
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use tokio::time::timeout;

use crate::fetches::{Flow, Which};
use crate::log::log;
use crate::node::Sending;
use crate::shown::{path, said as as_text};
use crate::{Config, Folders, FromFolder, LeftOut, Reply};

/// Of names that an agent is shown, in one answer.
const NAMES: usize = 20;
const NAMES_BYTES: usize = 4096;

/// How long the node waits at its end for what is being done.
const LAST: Duration = Duration::from_secs(5);

/// How long half files stay of which nobody knows when their message is over.
const FORGOTTEN: Duration = Duration::from_secs(7 * 24 * 60 * 60);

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

    /// Those that stay on this machine.
    pub fn ids_here(&self) -> Vec<MessageId> {
        let here = self.to.iter().filter(|(to, _)| to.machine.is_none());
        here.map(|(_, id)| *id).collect()
    }
}

/// The files of a message that is not sent yet, once for each session of this machine that it goes to.
pub struct Copies {
    pub files: Vec<SentFile>,
    pub left_out: Option<LeftOut>,
    /// Where they were read. Other machines get them from there later.
    pub from: FilesFrom,
    whole: HashMap<MessageId, Whole>,
}

impl Copies {
    /// Puts those of these messages in their place, all to sessions of this machine. The store has to keep the messages next. If one cannot be put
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
    Settle(Vec<Left>),
    /// The files of a message from another machine, until when it lives, and the messages of that machine whose files
    /// are here.
    Begin(Which, Vec<Found>, SystemTime, Vec<MessageId>),
    Whole(Which, Box<Flow>),
    Look,
    Delete(Vec<MessageId>),
}

/// Something half of a message.
pub struct Left {
    pub from: MachineKey,
    pub id: MessageId,
    /// What the store has of it.
    pub kept: Kept,
    /// It never comes any more, if it is not here.
    pub is_over: bool,
}

pub enum Done {
    Copied(Box<ToSend>, Result<Copies, String>),
    /// The messages that have files here.
    Seen {
        /// In their place, and not one that has something half too.
        arrived: Vec<MessageId>,
        /// Not settled, and whether the time is over.
        left: Vec<(MachineKey, MessageId, bool)>,
    },
    Settled(Vec<(MachineKey, MessageId)>),
    Begun(Which, Result<Box<Flow>, Refusal>),
    Whole(Which, Result<Box<Whole>, Refusal>),
    Nothing,
    /// Whatever it was, it did not come to its end.
    BrokeOff,
}

pub struct Files {
    worker: Result<Arc<Worker>, Fault>,
    /// For what is read here.
    pub rules: Rules,
    waiting: VecDeque<Job>,
    running: Option<JoinHandle<Done>>,
}

/// What each job needs.
struct Worker {
    received: Received,
    own: MachineKey,
    rules: Rules,
    leave_free: u64,
    from_a_machine: u64,
    /// What each fetch still needs.
    missing: Mutex<Vec<Weak<AtomicU64>>>,
    /// The node ends.
    stops: AtomicBool,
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
        let rules = Rules {
            limits: config.file_limits(),
            own: vec![
                folders.config.clone(),
                folders.data.clone(),
                folders.runtime.clone(),
            ],
            ..Rules::default()
        };
        let its = rules.clone();
        let received = Received::open(&folders.files(), &folders.half_files());
        let worker = match received {
            Ok(received) => {
                repair(&received, &own, store).await?;
                Ok(Arc::new(Worker {
                    received,
                    own,
                    rules,
                    leave_free: config.files_leave_free,
                    from_a_machine: config.files_from_a_machine,
                    missing: Mutex::default(),
                    stops: AtomicBool::new(false),
                }))
            }
            Err(why) => {
                log(&format!("no message can have files: {why}"));
                Err(why.fault())
            }
        };
        Ok(Self {
            worker,
            rules: its,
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
    pub fn settle(&mut self, messages: Vec<Left>) {
        if !messages.is_empty() {
            self.waiting.push_front(Job::Settle(messages));
            self.go_on();
        }
    }

    /// Whether there is a place for files.
    pub fn is_open(&self) -> bool {
        self.worker.is_ok()
    }

    pub fn begin(
        &mut self,
        which: Which,
        files: Vec<Found>,
        until: SystemTime,
        its: Vec<MessageId>,
    ) {
        self.add(Job::Begin(which, files, until, its));
    }

    pub fn whole(&mut self, which: Which, flow: Box<Flow>) {
        self.add(Job::Whole(which, flow));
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
            let worker = Arc::clone(worker);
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
            Done::BrokeOff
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
                for left in &messages {
                    tell(settle(&self.received, left));
                }
                let settled = messages.iter().map(|it| (it.from, it.id));
                return Done::Settled(settled.collect());
            }
            Job::Begin(which, files, until, its) => {
                return Done::Begun(which, self.begun(which, files, until, &its));
            }
            Job::Whole(which, flow) => return Done::Whole(which, flow.fetch.whole().map(Box::new)),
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
        Done::Nothing
    }

    /// What has to stay free now: also the room for what others still fetch.
    fn keeps_free(&self) -> u64 {
        let mut missing = self.missing.lock().unwrap_or_else(PoisonError::into_inner);
        missing.retain(|it| it.strong_count() > 0);
        let missing = missing.iter().filter_map(Weak::upgrade);
        let missing = missing.map(|it| it.load(Ordering::Relaxed));
        missing.fold(self.leave_free, u64::saturating_add)
    }

    fn begun(
        &self,
        which: Which,
        files: Vec<Found>,
        until: SystemTime,
        its: &[MessageId],
    ) -> Result<Box<Flow>, Refusal> {
        let Which { from, id, .. } = which;
        let bytes = files.iter().map(|file| file.bytes);
        let bytes = bytes.fold(0, u64::saturating_add);
        if bytes > self.from_a_machine {
            let most = self.from_a_machine;
            return Err(Fault::TooLarge { most }.into());
        }
        let has = self.received.bytes_of(&from, its, &id)?;
        if has.saturating_add(bytes) > self.from_a_machine {
            return Err(Fault::NoRoom.into());
        }
        let (limits, free) = (&self.rules.limits, self.keeps_free());
        let fetch = self
            .received
            .fetch(&from, &id, files, limits, free, until)?;
        let missing = Arc::new(AtomicU64::new(fetch.missing()));
        let mut all = self.missing.lock().unwrap_or_else(PoisonError::into_inner);
        all.push(Arc::downgrade(&missing));
        Ok(Box::new(Flow { fetch, missing }))
    }

    fn copies(&self, send: &ToSend, until: SystemTime) -> Result<Copies, Why> {
        let goes_on = || !self.stops.load(Ordering::Relaxed) && !send.reply.is_closed();
        let folder = Folder::open(Path::new(&send.from.folder), self.rules.clone())?;
        // Asked of the open one: at its path there may be another by now. When a folder was deleted, a new one may have its
        // number, and that cannot be told here.
        let is = send.from.is.map(|(disk, number)| FolderId { disk, number });
        let id = folder.id()?;
        if is != Some(id) {
            return Err(ANOTHER_FOLDER.into());
        }
        let walked = folder.walk(&send.from.paths)?;
        // All copies have to find room, before the first file is read.
        let ids = send.ids_here();
        let bytes = walked.files.iter().map(|file| file.bytes);
        let bytes = bytes.fold(0_u64, u64::saturating_add);
        let copies = u64::try_from(ids.len()).unwrap_or(u64::MAX);
        let free = self.keeps_free();
        // Another machine gets no copy from here: it fetches them where they lie.
        if !ids.is_empty() {
            self.received.has_room(bytes.saturating_mul(copies), free)?;
        }
        let mut found = Vec::new();
        for seen in &walked.files {
            if !goes_on() {
                return Err(STOPPED.into());
            }
            found.push(folder.found(seen)?);
        }
        let mut whole = HashMap::new();
        for id in &ids {
            let (found, limits) = (found.clone(), &self.rules.limits);
            let begun = self
                .received
                .begin(&self.own, id, found, limits, free, until);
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
            from: FilesFrom {
                folder: Path::new(&send.from.folder).into(),
                disk: id.disk,
                number: id.number,
            },
            whole,
        })
    }

    fn seen(&self) -> Result<Done, Refusal> {
        // First these: a message that is put in its place meanwhile is then in neither.
        let mut arrived = self.received.arrived()?;
        let halves = self.received.halves()?;
        let half: HashSet<_> = halves.iter().map(|half| half.id).collect();
        arrived.retain(|id| !half.contains(id));
        let left = halves.iter().map(|half| {
            let is_over = half.from == self.own || is_over(half);
            (half.from, half.id, is_over)
        });
        Ok(Done::Seen {
            arrived,
            left: left.collect(),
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

/// What it fetches from another machine waits for that one as long as the message lives.
fn is_over(half: &Half) -> bool {
    let now = SystemTime::now();
    match half.until {
        Some(until) => until <= now,
        None => half.begun + FORGOTTEN <= now,
    }
}

/// What a node that was killed has left: each message that was not settled.
async fn repair(received: &Received, own: &MachineKey, store: &Store) -> Result<(), StoreError> {
    let halves = received.halves().unwrap_or_else(|why| {
        tell(Err(why));
        Vec::new()
    });
    let paired = store.machines().await?;
    for half in &halves {
        let Half { from, id, .. } = *half;
        let is_paired = paired.iter().any(|it| it.partner.machine == from);
        let left = Left {
            from,
            id,
            kept: store.kept(own, &from, id).await?,
            is_over: !is_paired || is_over(half),
        };
        tell(settle(received, &left));
    }
    Ok(())
}

/// Ends what is half of a message, by what the store has of it.
fn settle(received: &Received, left: &Left) -> Result<(), Refusal> {
    let Left { from, id, .. } = left;
    match &left.kept {
        // Another machine offers it again, and then its files are here.
        Kept::No => {
            received.back(from, id)?;
            return match left.is_over {
                true => received.forget(from, id),
                false => Ok(()),
            };
        }
        // The power was lost before the disk had that they were put there. Whatever comes of it, the message is there.
        Kept::Waits(files) if !received.has(id)? => tell(put_back(received, from, id, files)),
        // They were whole when they were put there.
        Kept::Waits(_) | Kept::Ended => {}
    }
    received.settled(from, id)
}

/// The files that a message names.
pub fn named(files: &[SentFile]) -> Result<Vec<Found>, Fault> {
    let found = files.iter().map(|file| {
        Ok(Found {
            name: file.name.parse().map_err(Fault::Name)?,
            bytes: file.bytes,
            hash: *file.hash.as_bytes(),
        })
    });
    found.collect()
}

fn put_back(
    received: &Received,
    from: &MachineKey,
    id: &MessageId,
    files: &[SentFile],
) -> Result<(), Refusal> {
    let found = named(files)?;
    // It was sent, so it kept the limits of that time.
    let limits = bark_files::Limits {
        bytes: u64::MAX,
        ..bark_files::Limits::default()
    };
    let now = SystemTime::now();
    let taking = received.begin(from, id, found, &limits, 0, now)?;
    taking.whole()?.place().map(drop)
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

/// As many as an agent is shown. None if there are none.
fn few(names: &[String]) -> Option<LeftOut> {
    let mut bytes = 0_usize;
    let shown = names.iter().take(NAMES).map(|name| path(Path::new(name)));
    let shown = shown.take_while(|name| {
        bytes = bytes.saturating_add(name.len());
        bytes <= NAMES_BYTES
    });
    let names_shown: Vec<_> = shown.collect();
    (!names.is_empty()).then(|| LeftOut {
        more: names.len() - names_shown.len(),
        names: names_shown,
    })
}
