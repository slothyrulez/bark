use std::collections::{BTreeSet, HashMap, HashSet};
use std::fs::{self, File, TryLockError};
use std::future::Future;
use std::io::{self, ErrorKind};
use std::net::IpAddr;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use bark_files::{Next, Whole};
use bark_link::{Code, Giving, JoinError, Joined, LinkError, No};
use bark_proto::{
    Broadcast, ContentType, DEPTH_MAX, Draft, FRAME_MAX, Frame, MachineKey, MachineName, MailboxId,
    Message, MessageId, Page, Presence, Refusal, SESSIONS_MAX, SessionAddress, SessionName,
    SigningKey, Text, Verified,
};
use bark_store::{
    Anew, Break, Checked, Comer, Held, Here, Kept, Load, Notices, Paired, Pairing, PairingNews,
    Part, Partner, Receipt, Received, Renamed, Sender, Sent, Store, StoreError, ToGive, Told,
    Unended,
};
use jiff::Timestamp;
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinSet;
use tokio::time::{Instant, MissedTickBehavior, interval_at, sleep, sleep_until};

use crate::address::has_address;
use crate::asking::{Asked, Asking, NewOwners, Other, ToAll, What};
use crate::closing::Closing;
use crate::fetches::{Ended, Fetches, Flow, Unable, Which};
use crate::files::{self, Copies, Done, Files, Left, ToSend};
use crate::gives::{self, Gives};
use crate::line::AT_ONCE;
use crate::log::{self, log};
use crate::machines::{self, Machines};
use crate::sleep::{Clocks, Sleep};
use crate::{
    Config, ConfigError, Elsewhere, Exposed, FolderError, Folders, History, Holder, KeyError,
    LinkState, Machine, Missed, NOT_KNOWN, Outcome, PairingCode, Process, Reply, Request, Starters,
    Status, Unread, Unwoken, Writer, before_now, check, line, link_secret, open_private,
    signing_key, store_key,
};

/// The most messages in one answer to `Request::Log`.
pub const LOGGED: usize = 1000;

/// How often it looks for what has expired.
const SWEEP: Duration = Duration::from_secs(5 * 60);

/// How often it checks the history of steps, besides at its start.
const CHECK: Duration = Duration::from_secs(24 * 60 * 60);

/// How much of a mailbox it lists at once. Claude Code puts a result of more than 50,000 characters
/// into a file.
const LISTED: usize = 20;

/// How long no hook of a session has reported before nothing wakes it. Its first one reports within seconds, and
/// one that waits asks a new node again within 30 seconds.
const NO_HOOK: Duration = Duration::from_secs(60);

/// How long a hook says nothing of mail that the agent has listed, once it has mentioned that. The agent may not have
/// heard it, or may have forgotten it: a hook that was cut off, a summary of the conversation. The node hears of neither.
const REMINDED: Duration = Duration::from_secs(10 * 60);

/// What the user can do then.
const NOTHING_WAKES: &str = "https://github.com/slothyrulez/bark/blob/main/docs/troubleshooting.md#nothing-wakes-my-session";

/// How long a machine's further faults leave no line in the log.
const QUIET: Duration = Duration::from_secs(60);
const LISTED_BYTES: usize = 30_000;

pub const RECIPIENTS: usize = 100;

/// The most messages that one request ends: as many as wait in a full mailbox, unless the user allows more. Each
/// takes the node a while, and everybody else waits for that.
pub const ACKED_MAX: usize = 1000;

/// The file that a node holds locked in its data folder, and in the one of its socket.
const LOCK: &str = "bark.lock";

/// The most sessions that a quiet broadcast reaches.
pub const BROADCAST_MAX: usize = 100;

/// How long a copy of a broadcast lives, unless all messages live shorter.
const BROADCAST_TTL: Duration = Duration::from_secs(24 * 60 * 60);

/// After its start. Sessions notice that the node was gone and come back after about a second.
const SETTLING: Duration = Duration::from_secs(5);

/// Why a broadcast was not sent. Then there are no paired machines, or an older session asked.
const NOBODY: &str = "no other session runs now that it could reach";

/// Between two times that a session is woken. Measured with Claude Code 2.1.353: at 2 seconds the
/// tenth hook in a row started no turn, and at 2.5 all did.
const WAKE_GAP: Duration = Duration::from_secs(3);

/// How long one that was told and stays silent keeps that for itself once another one waits for the same mailbox.
const SILENT: Duration = Duration::from_secs(60);

const ITSELF: &str = "that machine has the signing key of this one, so they cannot be told apart";

const FILES_STAY_HERE: &str =
    "files go only to sessions on this machine so far: send it without `files`";

const HAS_ENDED: &str = "the program that asks has ended";
const NOT_ITS_SESSION: &str = "the session that it names did not start it";
const NO_SESSION_OF_ITS_OWN: &str = "no session of this process has a mailbox";
const OTHER_CONVERSATION: &str = "the session is not known to be in that conversation";
const SEVERAL_MAILBOXES: &str = "the sessions of this process have more than one mailbox";

#[derive(Debug, thiserror::Error)]
pub enum NodeError {
    #[error("another node runs already: it holds {}", bark_client::shown::path(.0))]
    Running(PathBuf),
    #[error(transparent)]
    Folder(#[from] FolderError),
    #[error(transparent)]
    Config(#[from] ConfigError),
    #[error(transparent)]
    Key(#[from] KeyError),
    #[error("the database {}: {source}", bark_client::shown::path(path))]
    Store { path: PathBuf, source: StoreError },
    #[error("cannot use {}: {source}", bark_client::shown::path(path))]
    Io { path: PathBuf, source: io::Error },
}

/// Each one needs an open file, and so does the database. A user's programs get 1024 by default. More
/// connections wait until others close.
const CONNECTIONS: usize = 512;

/// How often it looks whether this machine slept. Its clock stops in sleep, so that is this long after
/// it woke.
const LOOK: Duration = Duration::from_secs(1);

/// The one program that has the database open. Everything else asks it over a socket.
pub struct Node {
    store: Store,
    key: Arc<SigningKey>,
    config: Config,
    /// Where it comes from.
    config_file: PathBuf,
    /// `None` without an address to listen on.
    machines: Option<Machines>,
    asking: Asking,
    files: Files,
    fetches: Fetches,
    gives: Gives,
    /// Not before `bark/5`: a machine that speaks an older one closes the link at such a message.
    files_leave: bool,
    /// When each machine may again leave a line in the log about a message it handed on.
    quiet: HashMap<MachineKey, Instant>,
    listener: UnixListener,
    socket: PathBuf,
    /// Of each connection that has a mailbox.
    sessions: HashMap<u64, Session>,
    /// Connections that lost their mailbox to the same session in the background. They end when they
    /// ask for something.
    ended: HashSet<u64>,
    /// Who waits to wake each session: its hook, or the second connection of its server.
    waiting: HashMap<Woken, Waiting>,
    /// When each session was woken last.
    woken: HashMap<Woken, Instant>,
    /// For each connection that is still open.
    told: HashMap<u64, Waked>,
    /// The sessions that nothing wakes, by the connections that have their mailboxes: what their servers say.
    claims: HashMap<(u64, Unwoken), Claim>,
    /// Every process that runs and of which a hook has reported since this node started.
    hooked: HashSet<Process>,
    /// The news of pairings in the answer to each hook that has not said yet that it heard them.
    naming: HashMap<u64, (u64, Vec<PairingNews>)>,
    /// Who tests each connection of a hook, and waits until that has heard it.
    tests: HashMap<u64, oneshot::Sender<Reply>>,
    /// When a session may be woken that was woken just before.
    wake_at: Option<Instant>,
    /// When all sessions that had the node before are back.
    settled: Instant,
    /// The same for another machine, counted from when it connected: it cannot have started later.
    others_settle_in: Duration,
    /// When the history of steps was last checked, and where it was broken then.
    checked: Option<(i64, Option<Break>)>,
    /// To be said once there is a log.
    exposed: Vec<Exposed>,
    clocks: Box<dyn FnMut() -> Option<Duration> + Send + Sync>,
    has_address: Box<dyn Fn(IpAddr) -> bool + Send + Sync>,
    closing: Closing,
    hook_clock: Box<dyn Fn() -> Instant + Send + Sync>,
    /// When its process started, as [`Process::started`] counts.
    started: Option<u64>,
    /// `None` until the clocks were read once.
    sleep: Option<Sleep>,
    /// Last, so that nobody else starts before the rest is closed.
    _locks: [File; 2],
}

struct Session {
    mailbox: SessionName,
    /// What lasts as long as the session, and what is on the other side of this connection.
    holder: Option<Holder>,
    /// Whether it had this mailbox before it entered.
    is_back: bool,
    /// It has the mailbox of its window, and has not heard so.
    went_on: bool,
    /// The news of pairings that its hook has named, of those that it has not listed yet.
    named: Vec<PairingNews>,
    /// The conversation that has heard them.
    conversation: Option<String>,
    /// Whether a hook has named that too.
    is_confirmed: bool,
    /// Whether its own server has said that conversation. What only a hook has said may be about another session of the
    /// process, which has not entered yet.
    says_itself: bool,
    /// The one that its server was started for, if it was for that alone. No hook gives it another one. It may not have this
    /// one yet: then another session had the mailbox of that as this one entered.
    stands_for: Option<String>,
    /// When its hook has mentioned last what was listed before, in each conversation. One that is not in here has to hear of
    /// that at its next prompt.
    reminded: HashMap<Option<String>, Instant>,
    /// Which messages its server has got in full, by their positions, for each conversation. Another conversation has none of
    /// their texts.
    given: HashMap<Option<String>, HashSet<i64>>,
}

impl Session {
    fn process(&self) -> Option<Process> {
        self.holder.map(|its| its.session)
    }

    /// Whether it is one of this process, and has this conversation, if one is named.
    fn is(&self, of: Process, conversation: Option<&str>) -> bool {
        self.process() == Some(of)
            && (conversation.is_none() || conversation == self.conversation.as_deref())
    }

    /// Whether a hook that names this conversation cannot be of another session.
    fn is_the_one_for(&self, conversation: &str) -> bool {
        self.stands_for.as_deref() == Some(conversation)
            || self.says_itself && self.conversation.as_deref() == Some(conversation)
    }

    /// On the other side of its connection.
    fn server(&self) -> Option<Process> {
        self.holder.and_then(|its| its.server)
    }
}

/// Claude Code's are UUIDs. In bytes.
const CONVERSATION_MAX: usize = 100;

fn is_conversation(text: &str) -> bool {
    (1..=CONVERSATION_MAX).contains(&text.len())
}

/// Who asks for a mailbox. When a process ends, the system gives what that has started to another one, which may run on for
/// ever: who adopts is neither a session nor the starter of one. So of what has ended by now the word of the server counts,
/// which it noted at its start. Of what runs only that of the system.
///
/// `None` if the node cannot look. That is no reason to refuse anybody.
fn comes(
    pid: Option<i32>,
    shares_parent: bool,
    starters: Option<Starters>,
) -> Result<Option<Holder>, &'static str> {
    let Some(pid) = pid else {
        return Ok(None);
    };
    let not_there = || match Process::is_gone(pid) {
        true => Err(HAS_ENDED),
        false => Ok(None),
    };
    let mut above = Process::upwards(pid);
    let Some(server) = above.next() else {
        return not_there();
    };
    let above_it = above.next();
    // In a container it sees others. Another start time alone would say that it has ended, but it may be by chance that one
    // in a container has the same pid out here.
    let starters = starters.filter(|its| its.server == server);
    let of_session = starters.and_then(|its| its.of_session);
    // Asked after the system: any of them may end at any time.
    let is_orphan = above_it.is_some_and(Process::adopts)
        || starters.is_some_and(|its| its.of_server.has_ended());
    if is_orphan {
        // No session of its own is left above it. So the mailbox is in use until this ends, and not longer.
        return Ok(Some(Holder {
            session: server,
            server: Some(server),
            parent: of_session.and(Some(Process::ENDED)),
        }));
    }
    let session = match shares_parent {
        true => Some(server),
        false => above_it,
    };
    let Some(session) = session else {
        return not_there();
    };
    let parent = of_session.and_then(|said| {
        let now = match shares_parent {
            true => above_it,
            false => above.next(),
        };
        let is_orphan = now.is_some_and(Process::adopts) || (now != Some(said) && said.has_ended());
        match is_orphan {
            true => Some(Process::ENDED),
            false => now,
        }
    });
    Ok(Some(Holder {
        session,
        server: Some(server),
        parent,
    }))
}

/// As an older node left it, which took who adopts for the session: it has the mailbox for ever then. `None` if that is not so.
fn without_who_adopts(its: Holder) -> Option<Holder> {
    its.session.adopts().then(|| Holder {
        session: its.server.unwrap_or(Process::ENDED),
        ..its
    })
}

/// The mailboxes of sessions that run, other than the one that asks. After a start of the node they come
/// back one by one, and until then nobody gets theirs.
fn held(all: &[(SessionName, Holder)], own: Option<Holder>) -> Vec<SessionName> {
    let held = all.iter().filter(|(_, its)| is_held(its, own));
    held.map(|(name, _)| name.clone()).collect()
}

fn is_held(its: &Holder, own: Option<Holder>) -> bool {
    match own {
        // The same window may run several MCP servers, each with a mailbox.
        Some(own) if own.session == its.session => {
            its.server != own.server && its.server.is_some_and(|its| !its.has_ended())
        }
        _ => !its.session.has_ended(),
    }
}

struct Waiting {
    number: u64,
    /// Which one its session has, as this hook said.
    conversation: Option<String>,
    reply: oneshot::Sender<Reply>,
    /// It says `Heard`. Who does not has heard its answer as far as anybody knows.
    says_heard: bool,
    /// Its answer also has the newest message that is to wake. An older one could not read that.
    hears_newest: bool,
}

/// Whom a connection was told to wake.
struct Waked {
    woken: Woken,
    mailbox: SessionName,
    /// Of what, as long as it has not said that it heard it. The store does not count that as told yet, so when the
    /// node ends before the word comes, the next one tells it.
    unsaid: Option<Told>,
    /// When it no longer holds up the others: a process that is stopped neither says anything nor goes. Only from when
    /// another one waits, and that first one starts it for all: when it goes, a later one may be told sooner than after a
    /// whole minute. At worst the same mail is told twice.
    gives_way: Option<Instant>,
}

/// The word of a server that nothing wakes its session.
struct Claim {
    since: Instant,
    waiting: Waiting,
}

/// A session that is woken: by the hook of its process, or by its server. That one is known by the connection
/// that has the mailbox and not by the process above it: an agent program may run the servers of all its
/// sessions from one process.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Woken {
    Hook(Process),
    Server(u64),
}

/// Who is on the other side of a connection.
#[derive(Clone, Copy)]
struct Peer {
    number: u64,
    pid: Option<i32>,
}

/// From a connection to the node.
enum Event {
    Asked(Peer, Box<Request>, oneshot::Sender<Reply>),
    /// The connection has ended, and whether its hook could not be told what it waited for.
    Gone(u64, bool),
}

/// What a session sends, besides to whom.
#[derive(Clone)]
pub struct Sending {
    pub text: Text,
    pub content_type: Option<ContentType>,
    pub in_reply_to: Option<MessageId>,
    pub forward: Option<MessageId>,
    pub no_hurry: bool,
    /// The copies that wake nobody, also when the others do.
    pub quiet: Vec<MessageId>,
}

/// What is known of it before anything is done.
struct Looked {
    /// Those that were sent before: the client did not hear the answer.
    sent: HashSet<MessageId>,
    held: Option<Message>,
    /// Where each name leads.
    found: Vec<Option<(Target, MachineKey)>>,
}

impl Looked {
    fn is_known(&self) -> bool {
        !self.sent.is_empty()
    }
}

impl Node {
    /// Must run inside Tokio. `credentials` is what systemd puts in `CREDENTIALS_DIRECTORY`.
    pub async fn start(folders: &Folders, credentials: Option<&Path>) -> Result<Self, NodeError> {
        let exposed = folders.prepare()?;
        // Before anything is touched that another node may be using. Its database and its socket are
        // in different folders, and two nodes may share only one of them.
        let locks = [lock(&folders.data)?, lock(&folders.runtime)?];
        let config_file = folders.config.join("config.toml");
        let config = Config::load(&config_file)?;
        let store_key = store_key(folders, credentials)?;
        let key = Arc::new(signing_key(folders, credentials)?);
        let path = folders.database();
        let failed = |source| NodeError::Store {
            path: path.clone(),
            source,
        };
        let mut store = Store::open(&path, &store_key).await.map_err(failed)?;
        store.invite_ended().await.map_err(failed)?;
        let files = Files::open(folders, &config, key.machine_key(), &store);
        let files = files.await.map_err(failed)?;
        for (mailbox, its) in store.processes().await.map_err(failed)? {
            if let Some(its) = Holder::restored(&its).and_then(without_who_adopts) {
                store
                    .is_held_by(&mailbox, &its.stored())
                    .await
                    .map_err(failed)?;
            }
        }
        let machines = match config.listen {
            Some(at) => {
                let paired = store.machines().await.map_err(failed)?;
                let secret = link_secret(folders, credentials, !paired.is_empty())?;
                Some(Machines::open(secret, Arc::clone(&key), at, &paired).await)
            }
            None => None,
        };

        let socket = folders.socket();
        let listener = listen(&socket).map_err(|source| NodeError::Io {
            path: socket.clone(),
            source,
        })?;
        Ok(Self {
            store,
            key,
            config,
            config_file,
            machines,
            asking: Asking::default(),
            files,
            fetches: Fetches::default(),
            gives: Gives::default(),
            files_leave: false,
            quiet: HashMap::new(),
            listener,
            socket,
            sessions: HashMap::new(),
            ended: HashSet::new(),
            waiting: HashMap::new(),
            woken: HashMap::new(),
            told: HashMap::new(),
            claims: HashMap::new(),
            hooked: HashSet::new(),
            naming: HashMap::new(),
            tests: HashMap::new(),
            wake_at: None,
            settled: Instant::now() + SETTLING,
            others_settle_in: SETTLING,
            checked: None,
            exposed,
            clocks: Box::new(|| Clocks::read().map(Clocks::apart)),
            sleep: None,
            has_address: Box::new(has_address),
            closing: Closing::new(),
            hook_clock: Box::new(Instant::now),
            started: Process::with(std::process::id().cast_signed()).map(|own| own.started),
            _locks: locks,
        })
    }

    /// Reads how far apart the clock that goes on while this machine sleeps is from the one that
    /// stops, instead of reading them. For tests.
    #[doc(hidden)]
    pub fn clocks(
        mut self,
        apart: impl FnMut() -> Option<Duration> + Send + Sync + 'static,
    ) -> Self {
        self.clocks = Box::new(apart);
        self
    }

    /// Says whether this machine has an address, instead of [`has_address`]. For tests.
    #[doc(hidden)]
    pub fn addresses(mut self, has: impl Fn(IpAddr) -> bool + Send + Sync + 'static) -> Self {
        self.has_address = Box::new(has);
        self
    }

    /// Reads this for how long no hook has reported, and since when one has mentioned nothing, instead of the clock.
    /// For tests.
    #[doc(hidden)]
    pub fn hook_clock(mut self, now: impl Fn() -> Instant + Send + Sync + 'static) -> Self {
        self.hook_clock = Box::new(now);
        self
    }

    /// As if its process had started then. For tests.
    #[doc(hidden)]
    pub fn since(mut self, started: u64) -> Self {
        self.started = Some(started);
        self
    }

    /// Its store reads this clock instead of the system's. For tests.
    #[doc(hidden)]
    pub fn clock(mut self, clock: impl Fn() -> SystemTime + Send + Sync + 'static) -> Self {
        self.store = self.store.with_clock(clock);
        self
    }

    /// How long it waits from now for sessions to come back, before it sends a broadcast, and how long
    /// it takes other machines to be waiting for theirs. For tests.
    #[doc(hidden)]
    pub fn settled_after(mut self, time: Duration, others: Duration) -> Self {
        self.settled = Instant::now() + time;
        self.others_settle_in = others;
        self
    }

    /// Which processes have ended, instead of asking the system. And how long after the end of its session an empty
    /// mailbox closes, and one of nobody known after the start of the node. For tests.
    #[doc(hidden)]
    pub fn closes(
        mut self,
        after: Duration,
        unknown: Duration,
        has_ended: impl Fn(Process) -> bool + Send + Sync + 'static,
    ) -> Self {
        self.closing = Closing::with(after, unknown, has_ended);
        self
    }

    /// How long a message rests that there was no room for, and one that this disk damaged each time. For tests.
    #[doc(hidden)]
    pub fn rests_for(mut self, short: Duration, long: Duration) -> Self {
        self.fetches.rests_for(short, long);
        self
    }

    /// Files may go to other machines.
    #[doc(hidden)]
    pub fn files_leave(mut self) -> Self {
        self.files_leave = true;
        self
    }

    /// Works until `stop` is ready. Only this loop uses the store, and each step runs to its end, so
    /// neither a client that dies nor `stop` can interrupt one.
    pub async fn run(mut self, stop: impl Future<Output = ()>) {
        for exposed in &self.exposed {
            log(&exposed.to_string());
        }
        // Before anybody can ask how it went.
        self.check_or_log().await;
        let mut stop = std::pin::pin!(stop);
        let (events, mut next) = mpsc::channel(64);
        let mut connections = JoinSet::new();
        let mut number = 0;
        let mut paused = false;
        let mut pause = std::pin::pin!(sleep(Duration::ZERO));
        let mut sweep = tokio::time::interval(SWEEP);
        sweep.set_missed_tick_behavior(MissedTickBehavior::Delay);
        let mut check = interval_at(Instant::now() + CHECK, CHECK);
        check.set_missed_tick_behavior(MissedTickBehavior::Delay);
        let mut look = tokio::time::interval(LOOK);
        look.set_missed_tick_behavior(MissedTickBehavior::Delay);
        let mut closes = tokio::time::interval(self.closing.every());
        closes.set_missed_tick_behavior(MissedTickBehavior::Delay);
        loop {
            let (wake_at, asked_until) = (self.wake_at, self.asking.until());
            tokio::select! {
                () = &mut stop => break,
                Some(event) = next.recv() => self.handle(event).await,
                event = machines::next(&mut self.machines) => self.pairing(event).await,
                done = self.files.next() => {
                    self.is_done(done).await;
                    self.files.go_on();
                }
                (which, ended) = self.fetches.next() => self.fetched(which, ended),
                (machine, id) = self.gives.changed() => {
                    // As if that machine had said so. It says nothing.
                    let reason = Unable::Changed.word();
                    if let Err(error) = self.heard(machine, Frame::Refused { id, reason }).await {
                        log(&error.to_string());
                    }
                }
                _ = sweep.tick() => self.tidy().await,
                _ = check.tick() => self.check_or_log().await,
                _ = look.tick() => self.after_sleep(),
                _ = closes.tick() => self.close_or_log().await,
                () = sleep_until(wake_at.unwrap_or_else(Instant::now)), if wake_at.is_some() => {
                    self.wake_at = None;
                    self.wake().await;
                }
                () = sleep_until(asked_until.unwrap_or_else(Instant::now)), if asked_until.is_some() => {
                    let overdue = self.asking.overdue();
                    self.have_heard(overdue).await;
                }
                Some(_) = connections.join_next() => {}
                () = &mut pause, if paused => paused = false,
                accepted = self.listener.accept(), if !paused && connections.len() < CONNECTIONS => match accepted {
                    Ok((stream, _)) => {
                        number += 1;
                        connections.spawn(serve(stream, number, events.clone()));
                    }
                    Err(error) => {
                        log(&format!("cannot accept a connection: {error}"));
                        // It would fail again at once.
                        paused = true;
                        pause.as_mut().reset(Instant::now() + Duration::from_millis(100));
                    }
                },
            }
            // Whatever looked at a mailbox: their senders hear it now, not at the next sweep.
            if self.store.ended_by_time() {
                self.deliver_or_log().await;
            }
        }
        // While it still has the lock, so this is never the socket of the next node.
        let _ = fs::remove_file(&self.socket);
        if let Some(machines) = self.machines.take() {
            machines.end().await;
        }
        self.fetches.end().await;
        self.files.end().await;
        if let Err(error) = self.store.close().await {
            log(&format!("cannot close the database: {error}"));
        }
    }

    /// After a sleep, connections may be dead without anybody knowing. They would time out, but only
    /// after a while.
    fn after_sleep(&mut self) {
        let Some(apart) = (self.clocks)() else { return };
        let sleep = self.sleep.get_or_insert_with(|| Sleep::new(apart));
        let Some(slept) = sleep.woke(apart) else {
            return;
        };
        log(&format!(
            "this machine slept for {} s, so it connects again to the machines that it is paired with",
            slept.as_secs()
        ));
        if let Some(machines) = &mut self.machines {
            machines.start_over();
        }
    }

    async fn handle(&mut self, event: Event) {
        match event {
            // Without a reply the connection ends, and whoever asked enters again.
            Event::Asked(peer, ..) if self.ended.contains(&peer.number) => {}
            Event::Asked(peer, request, reply) => {
                // Who asks anything has the last answer, whatever becomes of this.
                self.has_heard(peer.number).await;
                // Sessions do not pair: only the user does.
                if request.pairs() && self.sessions.contains_key(&peer.number) {
                    let _ = reply.send(Reply::Failed("it has a mailbox already".into()));
                    return;
                }
                let request = match *request {
                    Request::Wait {
                        session,
                        conversation,
                        says_heard,
                    } => {
                        let waiting = Waiting {
                            number: peer.number,
                            conversation: conversation.filter(|it| is_conversation(it)),
                            reply,
                            says_heard,
                            hears_newest: false,
                        };
                        return self.wait(peer, session, waiting).await;
                    }
                    Request::WaitForMail | Request::WaitForNewestMail
                        if !self.sessions.contains_key(&peer.number) =>
                    {
                        let hears_newest = matches!(*request, Request::WaitForNewestMail);
                        return self.wait_for_mail(peer, hears_newest, reply).await;
                    }
                    Request::NothingWakes(why) if !self.sessions.contains_key(&peer.number) => {
                        return self.nothing_wakes(peer, why, reply);
                    }
                    Request::GaveUp { session } => return self.gave_up(peer, session, reply),
                    Request::Test(name) => return self.test(name, reply).await,
                    Request::Invite(label) => return self.invite(peer, label, reply),
                    Request::Invited => {
                        match &mut self.machines {
                            Some(machines) => machines.await_joining(peer.number, reply),
                            None => drop(reply.send(self.no_link())),
                        }
                        return;
                    }
                    Request::Join { code, label } => return self.join(&code, label, reply).await,
                    Request::Elsewhere | Request::MailboxesElsewhere => {
                        let knows_ids = matches!(*request, Request::MailboxesElsewhere);
                        return self.ask_machines(What::Who { knows_ids, reply }).await;
                    }
                    Request::NewOwners(writers) => return self.new_owners(writers, reply).await,
                    Request::ToAll {
                        id,
                        text,
                        content_type,
                    } => {
                        let number = peer.number;
                        let all = ToAll {
                            number,
                            id,
                            text,
                            content_type,
                            reply,
                        };
                        return self.send_to_all(all).await;
                    }
                    Request::SendFiles {
                        to,
                        text,
                        content_type,
                        in_reply_to,
                        no_hurry,
                        quiet,
                        files,
                    } => {
                        let what = Sending {
                            text,
                            content_type,
                            in_reply_to,
                            forward: None,
                            no_hurry,
                            quiet,
                        };
                        let number = peer.number;
                        let send = ToSend {
                            number,
                            to,
                            what,
                            from: files,
                            reply,
                        };
                        return self.send_files(send).await;
                    }
                    request => request,
                };
                let answer = self.answer(peer, request).await;
                let answer = answer.unwrap_or_else(|error| {
                    log(&error.to_string());
                    Reply::Failed(error.to_string())
                });
                // Nobody may be there any more. What was done stays done.
                let _ = reply.send(answer);
            }
            Event::Gone(number, is_unheard) => {
                self.ended.remove(&number);
                self.naming.remove(&number);
                if let Some(machines) = &mut self.machines
                    && machines.is_taken_back(number)
                {
                    self.end_invite().await;
                }
                self.waiting.retain(|_, waiting| waiting.number != number);
                self.claims.retain(|_, its| its.waiting.number != number);
                // Whoever tests it hears that from the end of the reply.
                self.tests.remove(&number);
                if let Some(told) = self.told.remove(&number)
                    && is_unheard
                {
                    self.woken.remove(&told.woken);
                    if told.unsaid.is_none()
                        && let Err(error) = self.store.unheard(&told.mailbox).await
                    {
                        log(&error.to_string());
                    }
                    self.wake().await;
                }
                self.leaves(number).await;
            }
        }
    }

    /// The session on this connection is gone, if it had one.
    async fn leaves(&mut self, number: u64) {
        // Nothing is left to wake: the connection that waits for it ends.
        self.waiting.remove(&Woken::Server(number));
        self.claims.retain(|(session, _), _| *session != number);
        if let Some(session) = self.sessions.remove(&number)
            && let Err(error) = self.store.leave(&session.mailbox).await
        {
            log(&error.to_string());
        }
    }

    /// The node hears that a connection has ended only after all that was asked before. Its server may have ended
    /// long ago, and whoever comes for the mailbox must not find it in use.
    async fn ended_leave(&mut self) {
        let has_ended = |its: &Session| its.server().is_some_and(Process::has_ended);
        let all = self.sessions.iter();
        let ended: Vec<_> = all
            .filter(|(_, its)| has_ended(its))
            .map(|(number, _)| *number)
            .collect();
        for number in ended {
            self.leaves(number).await;
        }
    }

    /// The mailbox that a session gets from the last one of its conversation, which may run on. An extension with many
    /// sessions in one process starts the next one while the last one still ends. All of this has to be so, and otherwise
    /// it gets the mailbox only if that is free:
    ///
    /// 1. Both say that they stand for their conversation. Who does not has no `parent` here.
    /// 2. It had no mailbox `before`. The last one names its mailbox when it comes back, so the two cannot take it in turns.
    /// 3. Folder and conversation lead to that mailbox, and the last one is still with that conversation.
    /// 4. The last one has ended, or what started it has. Or one program started both, and this one not before the last one. So
    ///    another agent program that runs the same conversation does not take the mailbox of the first one.
    async fn takes_from_the_last_one(
        &self,
        folder: &Path,
        before: Option<&SessionName>,
        conversation: Option<&str>,
        own: Option<Holder>,
        others: &[(SessionName, Holder)],
    ) -> Result<Option<SessionName>, StoreError> {
        let own = own.filter(|own| before.is_none() && own.parent.is_some());
        let (Some(own), Some(conversation)) = (own, conversation) else {
            return Ok(None);
        };
        let its = self.store.is_with(folder, conversation).await?;
        Ok(its.filter(|its| {
            let last = others.iter().find(|(name, _)| name == its);
            last.is_some_and(|(_, last)| last.is_followed_by(own))
        }))
    }

    /// Whoever is in this mailbox has none any more. If its server waits for mail, it hears of none: the mail there is
    /// that of the next one.
    fn is_taken_from(&mut self, mailbox: &SessionName) {
        let ended = self
            .sessions
            .extract_if(|_, session| session.mailbox == *mailbox);
        for (number, _) in ended {
            self.ended.insert(number);
            self.claims.retain(|(session, _), _| *session != number);
        }
        self.store.is_left(mailbox);
    }

    /// Usually the hook is there a moment before the MCP server, and then waits for that too.
    async fn wait(&mut self, peer: Peer, session: i32, waiting: Waiting) {
        let Some(process) = peer.pid.and_then(|pid| Process::above(session, pid)) else {
            let _ = waiting.reply.send(Reply::Failed(NOT_ITS_SESSION.into()));
            return;
        };
        self.reported(process, true);
        let conversation = waiting.conversation.clone();
        if let Some(old) = self.waiting.insert(Woken::Hook(process), waiting) {
            let _ = old.reply.send(Reply::Replaced);
        }
        if let Some(conversation) = conversation
            && let Some(session) = self.hooked_in(process, Some(&conversation))
        {
            self.names(session, conversation, true).await;
        }
        self.wake().await;
    }

    /// For the session of the process that asks, which nothing in the request names: the system says who is
    /// on the other side of the socket. So no process waits for a mailbox of another one.
    async fn wait_for_mail(
        &mut self,
        peer: Peer,
        hears_newest: bool,
        reply: oneshot::Sender<Reply>,
    ) {
        let number = peer.number;
        let Some((session, reply)) = self.session_of(peer, reply) else {
            return;
        };
        let session = Woken::Server(session);
        let waiting = Waiting {
            number,
            conversation: None,
            reply,
            says_heard: true,
            hears_newest,
        };
        if let Some(old) = self.waiting.insert(session, waiting) {
            let _ = old.reply.send(Reply::Replaced);
        }
        // Not everybody who waits: after a start of the node, every session asks.
        self.wake_one(session).await;
    }

    /// The connection that has the mailbox of the one session of the server that asks, and what to answer over. If
    /// there is not exactly one, the server hears that at once.
    fn session_of(
        &self,
        server: Peer,
        reply: oneshot::Sender<Reply>,
    ) -> Option<(u64, oneshot::Sender<Reply>)> {
        let server = server.pid.and_then(Process::with);
        let its = self.sessions.iter();
        let mut its = its.filter(|(_, session)| server.is_some() && session.server() == server);
        // Of one mailbox, the node lets in one connection of a process. With two, which one it means would
        // be a guess.
        let why = match (its.next(), its.next()) {
            (Some((session, _)), None) => return Some((*session, reply)),
            (None, _) => NO_SESSION_OF_ITS_OWN,
            (Some(_), Some(_)) => SEVERAL_MAILBOXES,
        };
        let _ = reply.send(Reply::Failed(why.into()));
        None
    }

    /// The server of a session says so. It waits, and what it says holds that long.
    fn nothing_wakes(&mut self, peer: Peer, why: Unwoken, reply: oneshot::Sender<Reply>) {
        let Some((session, reply)) = self.session_of(peer, reply) else {
            return;
        };
        let process = self.sessions.get(&session).and_then(Session::process);
        if why == Unwoken::NoHook && process.is_some_and(|it| self.hooked.contains(&it)) {
            let _ = reply.send(Reply::Noted);
            return;
        }
        self.claims_for(session, why, peer.number, reply);
    }

    /// What waited for the mail of this session says that it does not any more.
    fn gave_up(&mut self, peer: Peer, session: i32, reply: oneshot::Sender<Reply>) {
        let process = peer.pid.and_then(|pid| Process::above(session, pid));
        let Some(process) = process else {
            let _ = reply.send(Reply::Failed(NOT_ITS_SESSION.into()));
            return;
        };
        self.reported(process, false);
        let Some(session) = self.newest(process) else {
            let _ = reply.send(Reply::Failed(NO_SESSION_OF_ITS_OWN.into()));
            return;
        };
        self.claims_for(session, Unwoken::Extension, peer.number, reply);
    }

    fn claims_for(
        &mut self,
        session: u64,
        why: Unwoken,
        number: u64,
        reply: oneshot::Sender<Reply>,
    ) {
        let claim = Claim {
            since: (self.hook_clock)(),
            waiting: Waiting {
                number,
                conversation: None,
                reply,
                // It is told of no mail.
                says_heard: false,
                hears_newest: false,
            },
        };
        if let Some(old) = self.claims.insert((session, why), claim) {
            let _ = old.waiting.reply.send(Reply::Replaced);
        }
    }

    /// The session of this process, for a hook that it has started, and notes that the hook has reported.
    fn hooked_by(&mut self, peer: &Peer, session: i32) -> Option<Process> {
        let process = Process::above(session, peer.pid?)?;
        self.reported(process, false);
        Some(process)
    }

    /// A hook of this process has said something: they run there. One that `waits` shows too that whoever turned waking
    /// off has turned it on again.
    fn reported(&mut self, process: Process, waits: bool) {
        self.hooked.insert(process);
        let sessions = &self.sessions;
        let is_answered = |(session, why): &(u64, Unwoken), _: &mut Claim| {
            let its = sessions.get(session).and_then(Session::process);
            its == Some(process) && (waits || *why == Unwoken::NoHook)
        };
        for (_, claim) in self.claims.extract_if(is_answered) {
            let _ = claim.waiting.reply.send(Reply::Noted);
        }
    }

    /// Whether every hook of this session has reported to this node, if any did. The hooks of one that is older
    /// may have reported to the node before, and in a long turn none runs.
    fn would_know_its_hooks(&self, session: &u64) -> bool {
        let process = self.sessions.get(session).and_then(Session::process);
        process
            .zip(self.started)
            .is_some_and(|(its, own)| its.started > own)
    }

    /// The sessions that nothing wakes, where that is certain.
    fn unwoken(&self) -> Vec<(SessionName, Unwoken)> {
        let now = (self.hook_clock)();
        let claims = self
            .claims
            .iter()
            .filter(|((session, why), claim)| match why {
                Unwoken::NoHook => {
                    // The extension knows better why.
                    !self.claims.contains_key(&(*session, Unwoken::Extension))
                        && self.would_know_its_hooks(session)
                        && now.duration_since(claim.since) >= NO_HOOK
                }
                Unwoken::Extension => true,
            });
        let named = claims.filter_map(|((session, why), _)| {
            let mailbox = &self.sessions.get(session)?.mailbox;
            // Something waits to wake it after all.
            (self.presence(mailbox) == Presence::Running).then(|| (mailbox.clone(), *why))
        });
        let mut named: Vec<_> = named.collect();
        named.sort_by(|(one, _), (other, _)| one.cmp(other));
        named
    }

    /// Through the same hook as a message, but nothing is stored.
    async fn test(&mut self, name: SessionName, reply: oneshot::Sender<Reply>) {
        self.waiting.retain(|_, waiting| !waiting.reply.is_closed());
        let mut hooks = self.waiting.keys().copied();
        let hook = hooks.find(|woken| {
            matches!(woken, Woken::Hook(_)) && self.mailbox_of(*woken) == Some(&name)
        });
        if let Some(hook) = hook
            && let Some(waiting) = self.waiting.remove(&hook)
        {
            self.woken.insert(hook, Instant::now());
            self.tests.insert(waiting.number, reply);
            let _ = waiting.reply.send(Reply::Test);
            return;
        }
        let why = match self.presence(&name) {
            Presence::Away => self.why_away(&name).await.unwrap_or_else(|error| {
                log(&error.to_string());
                error.to_string()
            }),
            // No hook, so its server: that has an extension wake the session, with a sentence that says that
            // there is mail.
            Presence::Listening => format!(
                "a message wakes {name}, through the extension for its agent program. `bark test` cannot try \
                that: have another session send it a message"
            ),
            Presence::Running
                if let Some((_, why)) =
                    self.unwoken().into_iter().find(|(its, _)| *its == name) =>
            {
                match why {
                    Unwoken::NoHook => format!(
                        "nothing wakes {name}: no hook of bark has reported in that session. What to do: {NOTHING_WAKES}"
                    ),
                    Unwoken::Extension => format!(
                        "nothing wakes {name}: the extension for its agent program does not, or gave up after three \
                    tries of which it heard nothing. Or its user turned that off, or it is Claude Code outside of a terminal"
                    ),
                }
            }
            Presence::Running => format!(
                "{name} runs, but nothing waits to wake it. Either it is in the middle of a turn: then try \
                again when it is done. Or it was started before `bark setup --write`, or not in a \
                terminal: then start it again"
            ),
        };
        let _ = reply.send(Reply::Rejected(why));
    }

    /// The session on this connection has this conversation now, as itself or its hook says. The mailbox where
    /// it is from now on, if that is another one. Its hook `tells` the agent then, or whoever asked does. After an
    /// error it goes on where it is.
    async fn names(
        &mut self,
        session: u64,
        conversation: String,
        tells: bool,
    ) -> Option<SessionName> {
        let its = self.sessions.get_mut(&session)?;
        let is_new = its.conversation.as_ref() != Some(&conversation);
        if !is_new && its.is_confirmed {
            return None;
        }
        its.is_confirmed = true;
        if is_new {
            // After a `/clear` the agent knows nothing of what its hook has named.
            its.named.clear();
            its.conversation = Some(conversation.clone());
            its.says_itself = false;
        }
        let (own, mailbox) = (its.holder, its.mailbox.clone());
        let went = match is_new {
            true => {
                let went = self.goes_on(own, &mailbox, &conversation, !tells).await;
                // It may have got its name back from the new one that it left.
                went.map(|went| went.filter(|name| *name != mailbox))
            }
            false => {
                let confirms = self.store.confirms(&mailbox, &conversation).await;
                confirms.map(|()| None)
            }
        };
        went.unwrap_or_else(|error| {
            log(&error.to_string());
            None
        })
    }

    async fn goes_on(
        &mut self,
        own: Option<Holder>,
        mailbox: &SessionName,
        conversation: &str,
        hears: bool,
    ) -> Result<Option<SessionName>, StoreError> {
        self.ended_leave().await;
        let held = held(&self.holders().await?, own);
        let ended = Holder::ENDED.stored();
        let went = (self.store).goes_on(mailbox, conversation, &held, &ended, hears);
        let went = went.await?;
        if let Some(name) = &went {
            self.moved(mailbox, name).await;
        }
        Ok(went)
    }

    /// Who had each mailbox last, where that is known.
    async fn holders(&self) -> Result<Vec<(SessionName, Holder)>, StoreError> {
        let all = self.store.processes().await?.into_iter();
        let all = all.filter_map(|(name, its)| Some((name, Holder::restored(&its)?)));
        Ok(all.collect())
    }

    /// For the session of this holder, which is in the mailbox `from`.
    async fn rename(
        &mut self,
        from: &SessionName,
        to: &SessionName,
        own: Option<Holder>,
    ) -> Result<Renamed, StoreError> {
        let mut renamed = self.store.rename(from, to).await?;
        if renamed == Renamed::Taken {
            self.ended_leave().await;
            let is_free = match self.last_in(to).await? {
                Some(its) => !is_held(&its, own),
                // An older bark did not write down who it was.
                None => self.closing.has_ended(None),
            };
            if is_free {
                renamed = self.store.take_over(from, to).await?;
                // It knows nothing of the mail there.
                self.has_to_be_reminded(from);
            }
        }
        if renamed == Renamed::Done {
            self.moved(from, to).await;
        }
        Ok(renamed)
    }

    /// Whether the name `to` could be taken, if it were longer ago that the node started.
    async fn may_be_free_soon(&self, to: &SessionName) -> Result<bool, StoreError> {
        if self.closing.has_ended(None) {
            return Ok(false);
        }
        let mut absent = self.absent().await?.into_iter();
        let is_of_nobody_known = absent.any(|(name, holder)| name == *to && holder.is_none());
        Ok(is_of_nobody_known)
    }

    /// With what the user calls the machines in it.
    async fn listed(
        &self,
        own: MachineKey,
        page: Page,
        notices: Notices,
        pairings: Vec<PairingNews>,
    ) -> Result<Reply, StoreError> {
        // Also who wrote what they pass on.
        let from = page.messages.iter().flat_map(|it| it.message.chain());
        let named: Vec<_> = from
            .map(|it| it.from_machine)
            .chain(notices.notices.iter().map(|it| it.to_machine))
            .collect();
        let paired = match named.iter().any(|machine| *machine != own) {
            true => self.store.machines().await?,
            false => Vec::new(),
        };
        let paired = paired
            .into_iter()
            .filter(|it| named.contains(&it.partner.machine));
        let labels = paired.map(|it| (it.partner.machine, it.label)).collect();
        Ok(Reply::Inbox {
            machine: own,
            page,
            notices,
            pairings,
            labels,
            newer: Vec::new(),
        })
    }

    fn has_to_be_reminded(&mut self, mailbox: &SessionName) {
        let sessions = self.sessions.values_mut();
        for session in sessions.filter(|session| session.mailbox == *mailbox) {
            session.reminded.clear();
        }
    }

    /// Notes that this session gets this page in full, and marks what its conversation has had before.
    fn gives(&mut self, session: u64, after: i64, page: &mut Page) {
        let Some(session) = self.sessions.get_mut(&session) else {
            return;
        };
        let here: HashSet<_> = page.messages.iter().map(|it| it.position).collect();
        let last = match page.more {
            0 => i64::MAX,
            _ => here.iter().copied().max().unwrap_or(after),
        };
        // What is not on the page although its place is has ended.
        let waits = |at: &i64| *at <= after || *at > last || here.contains(at);
        for given in session.given.values_mut() {
            given.retain(waits);
        }
        let given = session.given.entry(session.conversation.clone());
        let given = given.or_default();
        for it in &mut page.messages {
            it.given = !given.insert(it.position);
        }
    }

    /// Whether the hook mentions now what the agent has listed before. In a line that is there anyway it always does.
    fn reminds(&mut self, session: u64, has_a_line: bool) -> bool {
        let now = (self.hook_clock)();
        let Some(session) = self.sessions.get_mut(&session) else {
            return true;
        };
        // The others hear of it anyway, so they need not be kept.
        let is_recent = |last: &mut Instant| now.duration_since(*last) < REMINDED;
        session.reminded.retain(|_, last| is_recent(last));
        let mentions = has_a_line || !session.reminded.contains_key(&session.conversation);
        if mentions {
            session.reminded.insert(session.conversation.clone(), now);
        }
        mentions
    }

    async fn moved(&mut self, from: &SessionName, to: &SessionName) {
        let sessions = self.sessions.values_mut();
        for session in sessions.filter(|session| session.mailbox == *from) {
            session.mailbox = to.clone();
        }
        self.closing.is_back(to);
        // If it is not heard, that is about the mail in the new one.
        let told = self.told.values_mut().map(|told| &mut told.mailbox);
        for mailbox in told.filter(|mailbox| *mailbox == from) {
            mailbox.clone_from(to);
        }
        // Mail may wait there that a closed session left.
        self.wake().await;
    }

    /// Names this mailbox after the title of its session. The name, if there is one to say. `hears` if the session is told
    /// so now.
    async fn titled(
        &mut self,
        own: &SessionName,
        title: &str,
        hears: bool,
    ) -> Result<Option<SessionName>, StoreError> {
        let named = self.store.entitle(own, title, hears).await?;
        if let Some(name) = &named
            && name != own
        {
            self.moved(own, name).await;
        }
        Ok(named)
    }

    /// Who had this mailbox last. After a start of the node that may run without being back.
    async fn last_in(&self, mailbox: &SessionName) -> Result<Option<Holder>, StoreError> {
        let last = self.store.process_of(mailbox).await?;
        Ok(last.and_then(|last| Holder::restored(&last)))
    }

    /// Whether the session that asks has to hear it. It hears it once.
    fn hears_that_it_went_on(&mut self, process: Process, conversation: Option<&str>) -> bool {
        let mut sessions = self.sessions.values_mut();
        sessions.any(|its| its.is(process, conversation) && std::mem::take(&mut its.went_on))
    }

    /// The hook on this connection names each pairing once, and says `Heard` when it has done so.
    fn not_named_yet(
        &mut self,
        number: u64,
        session: u64,
        mut news: Vec<PairingNews>,
    ) -> Vec<PairingNews> {
        self.naming.insert(number, (session, news.clone()));
        if let Some(session) = self.sessions.get(&session) {
            news.retain(|it| !session.named.contains(it));
        }
        news
    }

    fn mailbox(&self, of: Process) -> Option<&SessionName> {
        let session = self.sessions.get(&self.newest(of)?)?;
        Some(&session.mailbox)
    }

    /// Its newest connection, because an MCP server may be started again.
    fn newest(&self, of: Process) -> Option<u64> {
        self.newest_that(of, None)
    }

    /// The same of those that have this conversation, if one is named: a process may have several sessions.
    fn newest_that(&self, of: Process, conversation: Option<&str>) -> Option<u64> {
        self.newest_of(|session| session.is(of, conversation))
    }

    fn newest_of(&self, is_one: impl Fn(&Session) -> bool) -> Option<u64> {
        let its = self.sessions.iter().filter(|(_, session)| is_one(session));
        its.map(|(number, _)| *number).max()
    }

    /// The session whose hook says this. If none has that conversation yet, the one that stands for it goes on with it, or else
    /// the newest of those that stand for none. If there is no such one either, then its own is still to come.
    fn hooked_in(&self, process: Process, conversation: Option<&str>) -> Option<u64> {
        let stands_for = |conversation: Option<&str>| {
            self.newest_of(|its| {
                its.process() == Some(process) && its.stands_for.as_deref() == conversation
            })
        };
        let has_it = self.newest_that(process, conversation);
        has_it
            .or_else(|| stands_for(conversation))
            .or_else(|| stands_for(None))
    }

    fn mailbox_of(&self, woken: Woken) -> Option<&SessionName> {
        let session = match woken {
            Woken::Hook(process) => {
                let hook = self.waiting.get(&woken);
                let conversation = hook.and_then(|hook| hook.conversation.as_deref());
                self.hooked_in(process, conversation)?
            }
            Woken::Server(session) => session,
        };
        self.sessions.get(&session).map(|its| &its.mailbox)
    }

    /// Tells the hooks, and the servers that wait, about mail that their sessions have not been told about.
    async fn wake(&mut self) {
        // What nobody hears must not count as told.
        self.waiting.retain(|_, waiting| !waiting.reply.is_closed());
        let all: Vec<_> = self.waiting.keys().copied().collect();
        for woken in all {
            self.wake_one(woken).await;
        }
    }

    /// This connection has heard what it was told, so nobody is told that again.
    async fn has_heard(&mut self, number: u64) {
        if let Some(told) = self.told.remove(&number)
            && let Some(told) = told.unsaid
        {
            if let Err(error) = self.store.heard(&told).await {
                log(&error.to_string());
            }
            // What came meanwhile.
            self.wake().await;
        }
    }

    async fn wake_one(&mut self, woken: Woken) {
        let Some(mailbox) = self.mailbox_of(woken).cloned() else {
            return;
        };
        // One at a time: whoever is being told says whether that was heard, or goes, and then the others are asked again.
        let now = Instant::now();
        let told = self.told.values_mut();
        let holds = told.filter(|told| told.unsaid.is_some() && told.mailbox == mailbox);
        let until = holds.map(|told| *told.gives_way.get_or_insert(now + SILENT));
        if let Some(until) = until.max().filter(|until| *until > now) {
            self.wake_by(until);
            return;
        }
        if let Some(last) = self.woken.get(&woken)
            && last.elapsed() < WAKE_GAP
        {
            self.wake_by(*last + WAKE_GAP);
            return;
        }
        let says_heard = self
            .waiting
            .get(&woken)
            .is_some_and(|waiting| waiting.says_heard);
        let (from, unsaid) = match self.news(&mailbox, says_heard).await {
            Ok(news) => news,
            Err(error) => {
                log(&error.to_string());
                return;
            }
        };
        if !from.is_empty()
            && let Some(waiting) = self.waiting.remove(&woken)
        {
            self.woken.insert(woken, Instant::now());
            let newest = unsaid.as_ref().and_then(Told::newest);
            let told = Waked {
                woken,
                mailbox,
                unsaid,
                gives_way: None,
            };
            self.told.insert(waiting.number, told);
            let _ = waiting.reply.send(Reply::Unread(Unread {
                from,
                newest: newest.filter(|_| waiting.hears_newest),
                ..Unread::default()
            }));
        }
    }

    /// Looks again then, or before.
    fn wake_by(&mut self, at: Instant) {
        self.wake_at = Some(self.wake_at.map_or(at, |other| other.min(at)));
    }

    /// Whose mail there is to tell. For who says `Heard` it is told only then; else it is from now on.
    async fn news(
        &mut self,
        mailbox: &SessionName,
        says_heard: bool,
    ) -> Result<(Vec<(String, usize)>, Option<Told>), StoreError> {
        let (from, unsaid) = match says_heard {
            true => {
                let (from, told) = self.store.news(mailbox).await?;
                (from, Some(told))
            }
            false => (self.store.announce(mailbox).await?, None),
        };
        Ok((self.named(from).await?, unsaid))
    }

    /// Senders as a hook names them: by the label of their machine, if it is another one.
    async fn named(&self, senders: Vec<Sender>) -> Result<Vec<(String, usize)>, StoreError> {
        let own = self.key.machine_key();
        let paired = match senders.iter().any(|it| it.machine != own) {
            true => self.store.machines().await?,
            false => Vec::new(),
        };
        let name = |Sender { machine, session }: Sender| {
            let label = paired.iter().find(|it| it.partner.machine == machine);
            match (machine == own, label) {
                (true, _) => session.to_string(),
                (false, Some(paired)) => format!("{session}@{}", paired.label),
                (false, None) => format!("{session} on a machine that is not paired any more"),
            }
        };
        Ok(count(senders.into_iter().map(name)))
    }

    fn presence(&self, mailbox: &SessionName) -> Presence {
        let mut sessions = self.sessions.values();
        let mut waiting = self.waiting.keys();
        if waiting.any(|woken| self.mailbox_of(*woken) == Some(mailbox)) {
            Presence::Listening
        } else if sessions.any(|session| session.mailbox == *mailbox) {
            Presence::Running
        } else {
            Presence::Away
        }
    }

    async fn answer(&mut self, peer: Peer, request: Request) -> Result<Reply, StoreError> {
        let number = peer.number;
        if let Request::Runs { session } = request {
            if self.hooked_by(&peer, session).is_none() {
                return Ok(Reply::Failed(NOT_ITS_SESSION.into()));
            }
            return Ok(Reply::Noted);
        }
        if let Request::InConversation {
            session,
            conversation,
        } = request
        {
            let Some(process) = self.hooked_by(&peer, session) else {
                return Ok(Reply::Failed(NOT_ITS_SESSION.into()));
            };
            if is_conversation(&conversation)
                && let Some(session) = self.hooked_in(process, Some(&conversation))
            {
                self.names(session, conversation, true).await;
            }
            return Ok(Reply::Noted);
        }
        if let Request::Unread {
            session,
            conversation,
        } = request
        {
            let Some(process) = self.hooked_by(&peer, session) else {
                return Ok(Reply::Failed(NOT_ITS_SESSION.into()));
            };
            // What is said once stays for the one that it is for.
            let conversation = conversation.as_deref();
            let session = self.newest_that(process, conversation);
            let Some((session, its)) = session.and_then(|it| Some((it, self.sessions.get(&it)?)))
            else {
                return Ok(Reply::Unread(Unread::default()));
            };
            let mailbox = its.mailbox.clone();
            let unread = self.store.unread(&mailbox).await?;
            let pairings = self
                .not_named_yet(number, session, unread.pairings)
                .into_iter();
            // Not every hook names pairings. For one that does not, they are news at each prompt.
            let has_a_line = !unread.from.is_empty() || unread.notices > 0;
            let reminds = unread.listed > 0 && self.reminds(session, has_a_line);
            // It hears that once.
            let anew = self.store.named_anew(&mailbox).await?;
            return Ok(Reply::Unread(Unread {
                from: self.named(unread.from).await?,
                notices: unread.notices,
                listed: if reminds { unread.listed } else { 0 },
                pairings: pairings.map(|news| (news.change, news.label)).collect(),
                went_on: self.hears_that_it_went_on(process, conversation),
                went_to: (anew == Some(Anew::Moved)).then(|| mailbox.clone()),
                titled: (anew == Some(Anew::Titled)).then_some(mailbox),
                newest: None,
            }));
        }
        if let Request::Titled { session, title } = request {
            let Some(process) = self.hooked_by(&peer, session) else {
                return Ok(Reply::Failed(NOT_ITS_SESSION.into()));
            };
            let Some(own) = self.mailbox(process).cloned() else {
                return Ok(Reply::Titled(None));
            };
            return Ok(Reply::Titled(self.titled(&own, &title, true).await?));
        }
        if let Request::Called {
            session,
            conversation,
            title,
        } = request
        {
            let Some(process) = self.hooked_by(&peer, session) else {
                return Ok(Reply::Failed(NOT_ITS_SESSION.into()));
            };
            if self.newest(process).is_none() {
                return Ok(Reply::Failed(NO_SESSION_OF_ITS_OWN.into()));
            }
            let its = self.newest_that(process, Some(&conversation));
            let Some(its) = its.and_then(|it| self.sessions.get(&it)) else {
                return Ok(Reply::Failed(OTHER_CONVERSATION.into()));
            };
            let own = its.mailbox.clone();
            self.titled(&own, &title, false).await?;
            return Ok(Reply::Noted);
        }
        if let Request::IsBack = request {
            let session = self.sessions.get(&peer.number);
            return Ok(Reply::IsBack(
                session.is_some_and(|session| session.is_back),
            ));
        }
        let own = self.key.machine_key();
        if let Request::Log { id, at_most } = request {
            let tracks = self.store.tracks(&own, id, at_most.min(LOGGED)).await?;
            return Ok(Reply::Log(tracks));
        }
        if let Request::Check = request {
            return Ok(Reply::Checked(self.check().await?));
        }
        if let Request::Unpair(label) = request {
            let paired = self.store.machines().await?.into_iter();
            let mut its = paired.filter(|it| it.label == label);
            let machine = its.next().map(|it| it.partner.machine);
            let Some(link) = self.store.unpair(&label).await? else {
                let why = format!("no paired machine has the name {label}");
                return Ok(Reply::Rejected(why));
            };
            if let Some(machines) = &mut self.machines {
                machines.unpair(&link);
            }
            if let Some(machine) = machine {
                self.fetches.stop(&machine);
                self.gives.stop(&machine);
                // What is half of it goes.
                self.files.look();
            }
            return Ok(Reply::Unpaired);
        }
        // That it asked at all says that it has the answer before.
        if let Request::Heard = request {
            if let Some(test) = self.tests.remove(&number) {
                let _ = test.send(Reply::Noted);
            }
            if let Some((session, news)) = self.naming.remove(&number)
                && let Some(session) = self.sessions.get_mut(&session)
            {
                session.named = news;
            }
            return Ok(Reply::Noted);
        }
        if let Request::Version = request {
            return Ok(Reply::Version(crate::VERSION.clone()));
        }
        if let Request::Processes = request {
            let known = |session: &Session| Some((session.mailbox.clone(), session.process()?));
            let processes = self.sessions.values().filter_map(known);
            return Ok(Reply::Processes(processes.collect()));
        }
        if let Request::Ended(sent) = request {
            let absent = self.absent().await?.into_iter();
            let ended = absent.filter(|(_, holder)| self.closing.has_ended(*holder));
            let sessions: Vec<_> = ended.map(|(name, _)| name).collect();
            let own = self.key.machine_key();
            let mut messages = Vec::new();
            for id in sent {
                let lies_in = self.store.lies_in(&own, id).await?;
                if lies_in.is_some_and(|name| sessions.contains(&name)) {
                    messages.push(id);
                }
            }
            return Ok(Reply::Ended { sessions, messages });
        }
        if let Request::Unwoken = request {
            return Ok(Reply::Unwoken(self.unwoken()));
        }
        if let Request::LastStep = request {
            return Ok(Reply::LastStep(self.store.last_step().await?));
        }
        if let Request::Status = request {
            let Unended { mailboxes, queues } = self.store.unended(&own).await?;
            let with_presence = |load: Load| {
                let presence = self.presence(&load.name);
                (load, presence)
            };
            let (steps, since) = self.store.history_size().await?;
            return Ok(Reply::Status(Status {
                machine: own,
                mailboxes: mailboxes.into_iter().map(with_presence).collect(),
                queues,
                log: log::FILE.get().cloned(),
                history: Some(History {
                    steps,
                    since,
                    checked: self.checked,
                }),
                machines: self.paired().await?,
                link: Some(match &self.machines {
                    Some(machines) => machines.state(&self.has_address),
                    None => LinkState::Off,
                }),
            }));
        }
        let name = self.sessions.get(&number);
        let name = name.map(|session| session.mailbox.clone());
        let Some(name) = name else {
            let Request::Enter {
                folder,
                before,
                conversation,
                window,
                agent,
                shares_parent,
                starters,
                is_certain,
            } = request
            else {
                return Ok(Reply::Failed("enter a mailbox first".into()));
            };
            let folder = Path::new(&folder);
            let conversation = conversation.filter(|it| is_conversation(it));
            let came = match comes(peer.pid, shares_parent, starters) {
                Ok(came) => came,
                // It asked while the node was busy or stopped. The mailbox would be in use until its connection ends, and
                // that comes after the next session of its conversation.
                Err(why) => return Ok(Reply::Failed(why.into())),
            };
            let process = came.map(|its| its.session);
            // Its hook may have been there first, and knows better.
            let hook = process.and_then(|process| self.waiting.get(&Woken::Hook(process)));
            let hook = hook.filter(|hook| !hook.reply.is_closed());
            let by_hook = hook.and_then(|hook| hook.conversation.clone());
            let said = conversation.clone();
            let stands_for = conversation.clone().filter(|_| is_certain);
            // Unless it is the hook of another session in the same process, which is here already or still to come.
            let by_hook = by_hook.filter(|its| match &stands_for {
                Some(own) => own == its,
                None => {
                    let mut others = self.sessions.values();
                    !others.any(|it| it.process() == process && it.is_the_one_for(its))
                }
            });
            let conversation = match before {
                None => by_hook.clone().or(conversation),
                Some(_) => conversation,
            };
            let is_first = match &conversation {
                Some(its) => {
                    !self.store.has_come(its).await?
                        && self.store.mailbox_of(folder, its).await?.is_none()
                }
                None => false,
            };
            self.ended_leave().await;
            let all = self.holders().await?;
            let is_own = |its: &Holder| Some(its.session) == process;
            // What counted as its starter first stays so, whatever it says later.
            let noted = all
                .iter()
                .filter(|(_, its)| is_own(its))
                .find_map(|(_, its)| its.parent);
            let holder = came.map(|its| Holder {
                parent: its.parent.map(|now| noted.unwrap_or(now)),
                ..its
            });
            let written = holder.map(Holder::stored);
            let mut held = held(&all, holder);
            let (own, others): (Vec<_>, Vec<_>) = all.into_iter().partition(|(_, its)| is_own(its));
            let own = own.into_iter().map(|(name, _)| name);
            let own: Vec<_> = own.filter(|name| !held.contains(name)).collect();
            // Its name from before may be nobody's or another's by now, if a hook renamed the mailbox. An older
            // bark did not say which process it was.
            let its_own = match &before {
                Some(before) => {
                    let last = self.last_in(before).await?.map(|its| its.session);
                    let is_its = last.is_none() || last == process;
                    let leads_to = self.store.last_as(before).await?;
                    leads_to.filter(|_| is_its)
                }
                None => None,
            };
            let is_lost = before.is_some() && its_own.is_none();
            // A session that moved to the background left its mailbox in its window. It gets that when it
            // comes for the first time, and never later: what the window has then may be somebody else's.
            let mut its_window = others.iter().filter(|(_, its)| Some(its.session) == window);
            let left = match (its_window.next(), its_window.next()) {
                (Some((left, _)), None) if is_first && before.is_none() => {
                    self.store.is_in(folder, left).await?.then_some(left)
                }
                _ => None,
            };
            if let Some(conversation) = &conversation {
                let written = written.as_deref();
                self.store.comes(conversation, written, left).await?;
            }
            let its = conversation.as_deref();
            let from_the_last_one = self
                .takes_from_the_last_one(folder, before.as_ref(), its, holder, &others)
                .await?;
            if let Some(taken) = left.or(from_the_last_one.as_ref()) {
                self.is_taken_from(taken);
                held.retain(|name| name != taken);
            }
            let comer = Comer {
                before: before.as_ref().filter(|_| !is_lost),
                conversation: conversation.as_deref(),
                is_certain: stands_for.is_some(),
                held: &held,
                own: &own,
                // Who stands for a conversation knows it.
                is_lost: is_lost && stands_for.is_none(),
                process: written.as_deref(),
                ended: Some(&Holder::ENDED.stored()),
                agent: agent.as_ref(),
            };
            let name = self.store.enter_as(folder, &comer).await?;
            self.closing.is_back(&name);
            let went_on = left == Some(&name);
            // If it said an older one, a hook that names that one later moves it.
            let conversation = match conversation {
                Some(its) if self.store.is_now(&name, &its).await? => Some(its),
                _ => None,
            };
            let mailbox = self.store.leads_to(&name).await?;
            let is_back = match is_lost {
                true => own.contains(&name),
                false => its_own.is_some() && its_own == mailbox,
            };
            let says_itself = conversation.is_some() && conversation == said;
            let session = Session {
                mailbox: name.clone(),
                holder,
                is_back,
                went_on,
                named: Vec::new(),
                conversation,
                is_confirmed: false,
                says_itself,
                stands_for,
                reminded: HashMap::new(),
                given: HashMap::new(),
            };
            self.sessions.insert(number, session);
            // Who is back takes the name that it gets now for its own, and would not tell the agent.
            let went = match by_hook {
                Some(conversation) => self.names(number, conversation, is_back).await,
                None => None,
            };
            self.wake().await;
            return Ok(match went {
                None if went_on => Reply::WentOn(name),
                went => Reply::Entered(went.unwrap_or(name)),
            });
        };
        match request {
            Request::Enter { .. }
            | Request::Wait { .. }
            | Request::WaitForMail
            | Request::WaitForNewestMail
            | Request::NothingWakes(_)
            | Request::Unread { .. }
            | Request::InConversation { .. }
            | Request::Runs { .. }
            | Request::GaveUp { .. }
            | Request::Titled { .. }
            | Request::Called { .. }
            | Request::IsBack
            | Request::Status
            | Request::Processes
            | Request::Unwoken
            | Request::LastStep
            | Request::Ended(_)
            | Request::Version
            | Request::Heard
            | Request::Check
            | Request::Test(_)
            | Request::Invite(_)
            | Request::Invited
            | Request::Join { .. }
            | Request::Elsewhere
            | Request::MailboxesElsewhere
            | Request::NewOwners(_)
            | Request::ToAll { .. }
            | Request::SendFiles { .. }
            | Request::Unpair(_)
            | Request::Log { .. } => Ok(Reply::Failed("it has a mailbox already".into())),
            Request::Who => {
                let all = self.mailboxes().await?.into_iter();
                let others = all.filter(|(other, ..)| *other != name);
                let others = others.map(|(other, presence, _)| (other, presence));
                let others = others.collect();
                Ok(Reply::Who { name, others })
            }
            Request::Mailboxes => {
                let mut others = self.mailboxes().await?;
                let own = others.iter().position(|(other, ..)| *other == name);
                let Some(own) = own else {
                    return Ok(Reply::Failed("the mailbox is gone".into()));
                };
                let (own, _, id) = others.remove(own);
                let own = (own, id);
                Ok(Reply::Mailboxes { own, others })
            }
            Request::Inbox { after } => {
                let part = Part {
                    after,
                    at_most: LISTED,
                    bytes: LISTED_BYTES,
                };
                let mut page = self.store.mailbox(&name, part).await?;
                self.gives(number, after, &mut page);
                let (notices, pairings) = match after {
                    0 => (
                        self.store.notices(&name, LISTED).await?,
                        self.store.pairings(&name).await?,
                    ),
                    _ => (Notices::default(), Vec::new()),
                };
                // The agent may never see this list: the call was cancelled, for example.
                if !(page.messages.is_empty() && notices.notices.is_empty()) {
                    self.has_to_be_reminded(&name);
                }
                Ok(self.listed(own, page, notices, pairings).await?)
            }
            Request::InFull(id) => {
                let Some(messages) = self.store.with_id(&name, id).await? else {
                    let why = format!("no message {id} is in your mailbox");
                    return Ok(Reply::Rejected(why));
                };
                if messages.is_empty() {
                    let why = format!("the message {id} has ended, and its text is deleted then");
                    return Ok(Reply::Rejected(why));
                }
                if messages.iter().any(|it| !it.seen) {
                    self.has_to_be_reminded(&name);
                }
                if let Some(session) = self.sessions.get_mut(&number) {
                    let given = session.given.entry(session.conversation.clone());
                    let positions = messages.iter().map(|it| it.position);
                    given.or_default().extend(positions);
                }
                let page = Page { messages, more: 0 };
                let (notices, pairings) = (Notices::default(), Vec::new());
                Ok(self.listed(own, page, notices, pairings).await?)
            }
            Request::Ack(ids) if ids.len() > ACKED_MAX => {
                let why = format!("an acknowledgement names at most {ACKED_MAX} messages at once");
                Ok(Reply::Rejected(why))
            }
            Request::Ack(ids) => {
                let here = self.here();
                let ended = self.store.done_with(&here, &name, &ids).await?;
                // The messages have ended, whether or not their senders can be told now.
                self.delivered(ended.delivered).await;
                Ok(Reply::Acked(ended.done))
            }
            Request::Agent(agent) => {
                self.store.says(&name, &agent).await?;
                Ok(Reply::Noted)
            }
            Request::Conversation(conversation) => {
                let went = match is_conversation(&conversation) {
                    true => {
                        let went = self.names(number, conversation, false).await;
                        if let Some(session) = self.sessions.get_mut(&number) {
                            session.says_itself = true;
                        }
                        went
                    }
                    false => None,
                };
                // Whoever says its conversation itself has no hook that would tell it.
                let went = match went {
                    None => self.store.named_anew(&name).await?.map(|_| name),
                    went => went,
                };
                Ok(went.map_or(Reply::Noted, Reply::Entered))
            }
            Request::Rename(to) => {
                if to.passes_for_another() {
                    let reason = format!("a session named {to} could pass for somebody else");
                    return Ok(Reply::Rejected(reason));
                }
                let own = self.sessions.get(&number).and_then(|its| its.holder);
                let renamed = self.rename(&name, &to, own).await?;
                if renamed == Renamed::Taken && self.may_be_free_soon(&to).await? {
                    let reason = format!(
                        "nobody knows yet whether the session that had {to} still runs, because an older bark \
                         did not write down whose it was. If that is not back soon, the name is free: try again \
                         in some minutes"
                    );
                    return Ok(Reply::Rejected(reason));
                }
                Ok(Reply::Renamed(renamed))
            }
            Request::Send {
                to,
                text,
                content_type,
                in_reply_to,
                forward,
                no_hurry,
                quiet,
            } => {
                let what = Sending {
                    text,
                    content_type,
                    in_reply_to,
                    forward,
                    no_hurry,
                    quiet,
                };
                self.send(&name, to, what, None).await
            }
            Request::Broadcast {
                id,
                text,
                content_type,
            } => {
                let copies = self.hand_out(&name, id, text, content_type, Vec::new());
                Ok(match copies.await? {
                    Ok(copies) if copies.is_empty() => Reply::Rejected(NOBODY.into()),
                    Ok(copies) => {
                        let copies = copies.into_iter();
                        Reply::Broadcast(copies.map(|(_, to, copy)| (to, copy)).collect())
                    }
                    Err(why) => Reply::Rejected(why),
                })
            }
        }
    }

    /// Looks up each of the names. The answer is why it cannot be sent, if it cannot.
    async fn look(
        &mut self,
        name: &SessionName,
        to: &[(SessionAddress, MessageId)],
        what: &Sending,
    ) -> Result<Result<Looked, String>, StoreError> {
        // First, because each of them is looked up.
        if to.len() > RECIPIENTS {
            let reason = format!("a message goes to at most {RECIPIENTS} sessions at once");
            return Ok(Err(reason));
        }
        let ids: HashSet<_> = to.iter().map(|(_, id)| id).collect();
        if ids.len() < to.len() {
            return Ok(Err("two of its names have the same id".into()));
        }
        // Asked again: the client did not hear the answer.
        let mut sent = HashSet::new();
        for (_, id) in to {
            if self.store.fate(name, *id).await?.is_some() {
                sent.insert(*id);
            }
        }
        let is_known = !sent.is_empty();
        let in_reply_to = what.in_reply_to;
        let held = match what.forward {
            Some(id) if !is_known => match self.held(name, id, in_reply_to).await? {
                Ok(held) => Some(held),
                Err(why) => return Ok(Err(why)),
            },
            _ => None,
        };
        let bytes = what.text.as_str().len() + held.as_ref().map_or(0, Message::bytes);
        let own = self.key.machine_key();
        let paired = self.store.machines().await?;
        let mut found = Vec::new();
        for (to, _) in to {
            found.push(match &to.machine {
                None => {
                    let mailbox = self.store.goes_to(&to.session, &own, in_reply_to).await?;
                    mailbox.map(|it| (Target::Here(it), own))
                }
                Some(label) => paired.iter().find(|it| it.label == *label).map(|it| {
                    let machine = it.partner.machine;
                    (
                        Target::There(Box::new((machine, to.session.clone()))),
                        machine,
                    )
                }),
            });
        }
        if !is_known {
            let wrong = self.wrong(name, to, &found, &paired, bytes, in_reply_to);
            if let Some(wrong) = wrong.await? {
                return Ok(Err(wrong));
            }
        }
        Ok(Ok(Looked { sent, held, found }))
    }

    /// `files` are the copies that go with it.
    async fn send(
        &mut self,
        name: &SessionName,
        to: Vec<(SessionAddress, MessageId)>,
        what: Sending,
        mut files: Option<Copies>,
    ) -> Result<Reply, StoreError> {
        let looked = match self.look(name, &to, &what).await? {
            Ok(looked) => looked,
            Err(why) => return Ok(Reply::Rejected(why)),
        };
        let known = looked.is_known();
        let Looked { sent, held, found } = looked;
        let left_out = files.as_mut().and_then(|it| it.left_out.take());
        let own = self.key.machine_key();
        let Sending {
            text,
            content_type,
            in_reply_to,
            no_hurry,
            quiet,
            ..
        } = what;
        let mut depth = None;
        if let Some(id) = in_reply_to {
            for author in self.store.authors(name, id).await? {
                depth = depth.max(self.store.depth(name, &author, id).await?);
            }
        }
        let depth = depth.map_or(0, |answered| answered.saturating_add(1));
        let mut copies: Vec<(Target, MachineKey, SessionName, MessageId)> = Vec::new();
        let mut ids = Vec::new();
        for ((to, id), found) in to.into_iter().zip(found) {
            let Some((copy, machine)) = found else {
                ids.push([id, id]);
                continue;
            };
            match copies.iter().find(|(other, ..)| *other == copy) {
                Some((.., same)) => ids.push([id, *same]),
                // Its name led nowhere, or to the mailbox of another copy.
                None if known && !sent.contains(&id) => ids.push([id, id]),
                None => {
                    ids.push([id, id]);
                    copies.push((copy, machine, to.session, id));
                }
            }
        }
        let here = self.here();
        let (answered, delivered) = if known {
            // It says what the first time did, and ends nothing more.
            let to = copies.first().map_or(own, |(_, machine, ..)| *machine);
            let answered = match in_reply_to {
                Some(id) => Some(self.store.answered(name, id, &to).await?),
                None => None,
            };
            (answered, self.store.deliver(&here).await)
        } else {
            let sent_at_ms = now();
            let from_id = self.store.id_of(name).await?;
            let sign = |(_, machine, to, id): (_, MachineKey, SessionName, MessageId)| {
                let draft = Draft {
                    id,
                    from: name.clone(),
                    from_id,
                    to,
                    to_machine: machine,
                    in_reply_to,
                    depth,
                    broadcast: None,
                    no_hurry: no_hurry || quiet.contains(&id),
                    sent_at_ms,
                    content_type: content_type.clone(),
                    text: text.clone(),
                };
                match (&held, &files) {
                    (Some(held), _) => self.key.forward(draft, held.clone()),
                    (None, Some(its)) => self.key.sign_with_files(draft, its.files.clone()),
                    (None, None) => self.key.sign(draft),
                }
            };
            let messages: Vec<_> = copies.into_iter().map(sign).collect();
            if let Some(files) = &mut files {
                let here = messages.iter().map(Verified::message);
                let here = here.filter(|it| it.to_machine == own);
                let ids = here.map(|it| it.id);
                if let Err(why) = files.place(ids) {
                    return Ok(Reply::Rejected(why));
                }
            }
            let expires_in = self.config.message_ttl;
            let from = files.as_ref().map(|its| &its.from);
            let sent = match from {
                Some(from) => {
                    let sent = self
                        .store
                        .send_with_files(&here, &messages, expires_in, from);
                    sent.await
                }
                None => self.store.send(&here, None, &messages, expires_in).await,
            };
            let sent = match sent {
                Err(used @ StoreError::IdUsed) => return Ok(Reply::Rejected(used.to_string())),
                sent => sent?,
            };
            if let Some(machines) = &self.machines {
                for message in &messages {
                    machines.nudge(&message.message().to_machine);
                }
            }
            (sent.done, sent.delivered)
        };
        // From here on they are kept, so a failure must not say that nothing was done.
        self.delivered(delivered).await;
        let mut outcomes = Vec::new();
        for ids in ids {
            outcomes.push(self.outcome(name, ids).await);
        }
        Ok(Reply::Sent {
            outcomes,
            answered,
            too_deep: depth > DEPTH_MAX,
            left_out,
        })
    }

    /// To sessions of this machine, with files. They are copied first, and everybody else is answered meanwhile.
    async fn send_files(&mut self, send: ToSend) {
        let answer = match self.may_send_files(&send).await {
            Ok(None) => {
                let until = SystemTime::now() + self.config.message_ttl;
                return self.files.copy(send, until);
            }
            Ok(Some(answer)) => answer,
            Err(error) => {
                log(&error.to_string());
                Reply::Failed(error.to_string())
            }
        };
        let _ = send.reply.send(answer);
    }

    /// Before any file is read. The answer is for one that is not sent now.
    async fn may_send_files(&mut self, send: &ToSend) -> Result<Option<Reply>, StoreError> {
        let rejected = |why: &str| Ok(Some(Reply::Rejected(why.into())));
        let Some(session) = self.sessions.get(&send.number) else {
            return Ok(Some(Reply::Failed("enter a mailbox first".into())));
        };
        let name = session.mailbox.clone();
        if !self.files_leave && send.to.iter().any(|(to, _)| to.machine.is_some()) {
            return rejected(FILES_STAY_HERE);
        }
        match self.look(&name, &send.to, &send.what).await? {
            Ok(looked) if looked.is_known() => {
                let sent = self.send(&name, send.to.clone(), send.what.clone(), None);
                return Ok(Some(sent.await?));
            }
            Ok(_) => {}
            Err(why) => return rejected(&why),
        }
        let own = self.key.machine_key();
        for id in send.ids() {
            // Its files would be put where those of the other one are.
            if self.store.kept(&own, &own, id).await? != Kept::No {
                return rejected(&StoreError::IdUsed.to_string());
            }
        }
        Ok(None)
    }

    async fn is_done(&mut self, done: Done) {
        let done = match done {
            Done::Copied(send, copies) => {
                self.copied(*send, copies).await;
                Ok(())
            }
            Done::Seen { arrived, left } => self.clear(arrived, left).await,
            Done::Settled(messages) => {
                self.settled(&messages);
                Ok(())
            }
            Done::Begun(which, begun) => {
                match begun {
                    Ok(flow) => self.flows(which, flow),
                    Err(why) => self.unable(which, Unable::of(why.fault())),
                }
                Ok(())
            }
            Done::Whole(which, whole) => self.is_whole(which, whole).await,
            Done::Nothing => Ok(()),
            Done::BrokeOff => {
                for machine in self.fetches.lost() {
                    self.hang_up(&machine);
                }
                Ok(())
            }
        };
        if let Err(error) = done {
            log(&error.to_string());
        }
    }

    /// Everything is looked at again: that took a while.
    async fn copied(&mut self, send: ToSend, copies: Result<Copies, String>) {
        let ids = send.ids_here();
        let ToSend {
            number,
            to,
            what,
            reply,
            ..
        } = send;
        let name = self.sessions.get(&number).map(|it| it.mailbox.clone());
        let answer = match (name.filter(|_| !reply.is_closed()), copies) {
            // Nobody waits for it any more.
            (None, _) => None,
            (Some(_), Err(why)) => Some(Reply::Rejected(why)),
            (Some(name), Ok(copies)) => {
                let sent = self.send(&name, to, what, Some(copies)).await;
                Some(sent.unwrap_or_else(|error| {
                    log(&error.to_string());
                    Reply::Failed(error.to_string())
                }))
            }
        };
        // Whatever was said, it counts what the store has.
        self.settle(ids).await;
        if let Some(answer) = answer {
            let _ = reply.send(answer);
        }
    }

    /// For messages of this machine whose files are here. When the store cannot say it, they stay for the next time.
    async fn settle(&mut self, ids: Vec<MessageId>) {
        let own = self.key.machine_key();
        let mut all = Vec::new();
        for id in ids {
            match self.store.kept(&own, &own, id).await {
                Ok(kept) => all.push(Left {
                    from: own,
                    id,
                    kept,
                    is_over: true,
                }),
                Err(error) => log(&error.to_string()),
            }
        }
        self.files.settle(all);
    }

    /// Deletes the files that nobody needs any more.
    async fn clear(
        &mut self,
        mut arrived: Vec<MessageId>,
        left: Vec<(MachineKey, MessageId, bool)>,
    ) -> Result<(), StoreError> {
        let own = self.key.machine_key();
        let paired = match left.iter().any(|(from, ..)| *from != own) {
            true => self.store.machines().await?,
            false => Vec::new(),
        };
        let mut unsettled = Vec::new();
        for (from, id, is_over) in left {
            if self.fetches.from(&from) == Some(id) {
                continue;
            }
            let is_paired = from == own || paired.iter().any(|it| it.partner.machine == from);
            unsettled.push(Left {
                from,
                id,
                kept: self.store.kept(&own, &from, id).await?,
                is_over: is_over || !is_paired,
            });
        }
        self.files.settle(unsettled);
        if !arrived.is_empty() {
            let own = self.key.machine_key();
            let needed = self.store.needs_files(&own, self.config.files_kept).await?;
            arrived.retain(|id| !needed.contains(id));
            self.files.delete(arrived);
        }
        Ok(())
    }

    /// Another machine wants the files of a message.
    async fn is_asked_for(&mut self, machine: MachineKey, giving: Giving) {
        let id = giving.message();
        match self.store.to_give(&machine, id).await {
            Ok(ToGive::Nothing) => self.gives.no(giving, No::NotForYou),
            Ok(ToGive::Over) => self.gives.no(giving, No::Over),
            Ok(ToGive::Files {
                files,
                from,
                expires_in,
            }) => match files::named(&files) {
                Ok(files) => {
                    let rules = self.files.rules.clone();
                    let files = gives::Files {
                        message: id,
                        files,
                        from,
                        rules,
                    };
                    self.gives.give(machine, giving, files, expires_in);
                }
                Err(_) => self.gives.no(giving, No::NotForYou),
            },
            // It asks again.
            Err(error) => log(&error.to_string()),
        }
    }

    /// Whether the message can be answered now. Else its files are fetched first, and the answer comes later.
    async fn takes_files(
        &mut self,
        machine: MachineKey,
        message: Verified,
        expires_in: Duration,
    ) -> Result<Option<Frame>, StoreError> {
        let (own, limits) = (self.key.machine_key(), self.config.limits());
        let its = message.message();
        let id = its.id;
        let refused = |reason| Ok(Some(Frame::Refused { id, reason }));
        let flows = self.fetches.from(&machine);
        // The machine has a new link, and says again what was not answered over the old one.
        if flows == Some(id) {
            return Ok(None);
        }
        let answer = self.store.would_answer(&own, &machine, &message, &limits);
        match answer.await? {
            Some(Received::Accepted) => return Ok(Some(Frame::Accepted { id })),
            Some(Received::Refused(reason)) => return refused(reason),
            None => {}
        }
        // No machine gives the files of what it passes on.
        if its.forward.as_deref().is_some_and(files::has_any) {
            return refused(Unable::Bad.word());
        }
        let names = its
            .files
            .iter()
            .map(|file| (file.name.as_str(), file.bytes));
        let files = bark_files::check(names, &self.config.file_limits())
            .map_err(|why| why.fault())
            .and_then(|_| files::named(&its.files));
        let files = match files {
            Ok(files) => files,
            Err(fault) => return refused(Unable::of(fault).word()),
        };
        if flows.is_some() {
            return refused(Unable::OneAtATime.word());
        }
        if !self.files.is_open() || self.fetches.is_resting(&machine, id) {
            return refused(Unable::NoRoom.word());
        }
        let kept = self.config.files_kept;
        let its = self.store.needs_files_of(&machine, kept).await?;
        let until = SystemTime::now() + expires_in;
        let which = self.fetches.add(machine, message, until);
        self.files.begin(which, files, until, its);
        Ok(None)
    }

    /// Begins to fetch, or goes on.
    fn flows(&mut self, which: Which, mut flow: Box<Flow>) {
        let left = self.fetches.get(which).and_then(|one| one.left());
        let Some(left) = left else {
            drop(flow);
            return self.is_over(which);
        };
        // All of it can be there from before. Then the other machine need not be asked.
        if flow.fetch.next() == Next::Done {
            return self.files.whole(which, flow);
        }
        let machines = self.machines.as_ref();
        match machines.and_then(|it| it.fetch(&which.from, which.id)) {
            Some(dial) => self.fetches.flows(which, dial, flow, left),
            // The other machine offers it again when there is a link.
            None => drop(self.fetches.remove(which)),
        }
    }

    fn fetched(&mut self, which: Option<Which>, ended: Ended) {
        let Some(which) = which else { return };
        match ended {
            Ended::Whole(flow) => self.files.whole(which, flow),
            Ended::Broke(flow) => self.flows(which, flow),
            Ended::Refused(why) => self.unable(which, Unable::of(why.fault())),
            Ended::Over => self.is_over(which),
            Ended::BrokeOff => {
                log("the fetching of files broke off: a panic");
                self.hang_up(&which.from);
            }
        }
    }

    /// The files of a message are there. Now they are put in their place, then the store keeps the message, and then
    /// they are settled. Only after that the other machine hears of it.
    async fn is_whole(
        &mut self,
        which: Which,
        whole: Result<Box<Whole>, bark_files::Refusal>,
    ) -> Result<(), StoreError> {
        let one = self.fetches.get(which);
        let Some((one, left)) = one.and_then(|one| one.left().map(|left| (one, left))) else {
            drop(whole);
            self.is_over(which);
            return Ok(());
        };
        let message = one.message.clone();
        let placed = match whole {
            // This disk has lost some of it.
            Err(why) if why.fault() == bark_files::Fault::Changed && one.tries_again() => {
                let until = one.until;
                let kept = self.config.files_kept;
                let its = self.store.needs_files_of(&which.from, kept).await;
                if let Err(error) = &its {
                    log(&error.to_string());
                }
                let files = files::named(&message.message().files);
                let (Ok(its), Ok(files)) = (its, files) else {
                    // Else nothing would ever come from that machine again.
                    self.fetches.remove(which);
                    self.hang_up(&which.from);
                    return Ok(());
                };
                self.files.begin(which, files, until, its);
                return Ok(());
            }
            whole => whole.and_then(|whole| whole.place()),
        };
        if let Err(why) = placed {
            self.unable(which, Unable::of(why.fault()));
            return Ok(());
        }
        let (own, limits) = (self.key.machine_key(), self.config.limits());
        let Which { from, id, .. } = which;
        let received = self
            .store
            .receive(&own, &from, &message, left, &limits)
            .await;
        // What this counts is what the store has, whatever it said.
        let kept = self.store.kept(&own, &from, id).await;
        let (received, kept) = match (received, kept) {
            (Ok(received), Ok(kept)) => (received, kept),
            (Err(error), _) | (_, Err(error)) => {
                // It stays as it is until the next look at what is left, and the machine offers it again.
                self.fetches.remove(which);
                self.hang_up(&from);
                return Err(error);
            }
        };
        let (answer, is_over) = match received {
            Received::Accepted => (Frame::Accepted { id }, false),
            Received::Refused(reason) => (Frame::Refused { id, reason }, !reason.is_retryable()),
        };
        if let Some(one) = self.fetches.get(which) {
            one.answer = Some(answer);
        }
        self.files.settle(vec![Left {
            from,
            id,
            kept,
            is_over,
        }]);
        self.wake().await;
        Ok(())
    }

    /// The machines that wait for these hear of them.
    fn settled(&mut self, messages: &[(MachineKey, MessageId)]) {
        for (from, id) in messages {
            if let Some(answer) = self.fetches.answer(from, *id) {
                self.tell(from, answer);
            }
        }
    }

    /// The files of a message cannot be taken, now or for good.
    fn unable(&mut self, which: Which, why: Unable) {
        let Some(one) = self.fetches.remove(which) else {
            return self.forget(which);
        };
        if why.is_for_good() {
            self.forget(which);
        } else if why == Unable::NoRoom {
            self.fetches.rests(&one);
        }
        let (id, reason) = (which.id, why.word());
        self.tell(&which.from, Frame::Refused { id, reason });
    }

    /// Nobody waits for the message any more, and nobody is told.
    fn is_over(&mut self, which: Which) {
        self.fetches.remove(which);
        self.forget(which);
    }

    fn forget(&mut self, which: Which) {
        self.files.settle(vec![Left {
            from: which.from,
            id: which.id,
            kept: Kept::No,
            is_over: true,
        }]);
    }

    /// The machine dials again, and says again what was not answered.
    fn hang_up(&mut self, machine: &MachineKey) {
        if let Some(machines) = &mut self.machines {
            machines.hang_up(machine);
        }
    }

    /// To all sessions, once the paired machines have said who is there.
    async fn send_to_all(&mut self, all: ToAll) {
        let mailbox = self.sessions.get(&all.number).map(|it| it.mailbox.clone());
        let known = match mailbox {
            Some(name) => self.store.copies(&name, all.id).await,
            None => {
                let _ = all
                    .reply
                    .send(Reply::Failed("enter a mailbox first".into()));
                return;
            }
        };
        match known {
            Ok(copies) if copies.is_empty() => match self.not_now(&all.text) {
                Some(why) => drop(all.reply.send(Reply::Rejected(why))),
                None => self.ask_machines(What::ToAll(all)).await,
            },
            // Asked again: the client did not hear the answer.
            Ok(_) => self.reach(all, Vec::new()).await,
            Err(error) => {
                log(&error.to_string());
                let _ = all.reply.send(Reply::Failed(error.to_string()));
            }
        }
    }

    async fn reach(&mut self, all: ToAll, mut others: Vec<Other>) {
        // Whoever left did not hear that anything was sent, and asks again.
        if all.reply.is_closed() {
            return;
        }
        let Some(session) = self.sessions.get(&all.number) else {
            return;
        };
        let name = session.mailbox.clone();
        // One may have left while the others were waited for. What is sent to it would arrive later.
        let connected = self.machines.as_ref().map(Machines::connected);
        let connected = connected.unwrap_or_default();
        for other in &mut others {
            if !connected.contains(&other.machine) {
                other.said = Elsewhere::NotConnected;
                other.is_new = false;
            }
        }
        let ToAll {
            id,
            text,
            content_type,
            reply,
            ..
        } = all;
        let reached = self.try_reach(&name, id, text, content_type, &others).await;
        let reached = reached.unwrap_or_else(|error| {
            log(&error.to_string());
            Reply::Failed(error.to_string())
        });
        let _ = reply.send(reached);
    }

    async fn try_reach(
        &mut self,
        name: &SessionName,
        id: MessageId,
        text: Text,
        content_type: Option<ContentType>,
        others: &[Other],
    ) -> Result<Reply, StoreError> {
        let own = self.key.machine_key();
        let paired = self.store.machines().await?;
        let mut there = Vec::new();
        for Other { machine, said, .. } in others {
            // It may have been unpaired meanwhile.
            let is_paired = paired.iter().any(|it| it.partner.machine == *machine);
            if let (true, Elsewhere::Mailboxes { mailboxes, more }) = (is_paired, said) {
                let live = mailboxes.iter().filter(|(_, is, _)| *is != Presence::Away);
                // It names those that run first, so more of them run only if all of these do.
                let more = match live.clone().count() == mailboxes.len() {
                    true => usize::try_from(*more).unwrap_or(usize::MAX),
                    false => 0,
                };
                let live: BTreeSet<_> = live.map(|(name, ..)| name.clone()).collect();
                there.push((live.len().saturating_add(more), *machine, live));
            }
        }
        // The small ones first, so one with very many leaves the room to the others. One that lies can
        // take room from a bigger one, but the sender hears who was left out.
        there.sort_by_key(|(count, ..)| *count);
        let copies = self.hand_out(name, id, text, content_type, there).await?;
        let copies = match copies {
            Ok(copies) => copies,
            Err(why) => return Ok(Reply::Rejected(why)),
        };
        if copies.is_empty() && paired.is_empty() {
            return Ok(Reply::Rejected(NOBODY.into()));
        }
        let missed = paired.iter().filter_map(|it| {
            let machine = it.partner.machine;
            let gets_it = copies.iter().any(|(to, ..)| *to == machine);
            let its = others.iter().find(|it| it.machine == machine);
            Some((it.label.clone(), missed_by(its, gets_it)?))
        });
        let missed = missed.collect();
        let is_sent = !copies.is_empty();
        let address = |(to, session, outcome)| {
            let machine = match to == own {
                true => None,
                // Unpaired since it was sent.
                false => Some(paired.iter().find(|it| it.partner.machine == to)?),
            };
            let machine = machine.map(|it| it.label.clone());
            Some((SessionAddress { session, machine }, outcome))
        };
        let copies: Vec<_> = copies.into_iter().filter_map(address).collect();
        if is_sent && copies.is_empty() {
            let why = "it went only to machines that are not paired any more";
            return Ok(Reply::Failed(why.into()));
        }
        Ok(Reply::ToAll { copies, missed })
    }

    /// One copy for each session that runs here, and for those `there`, as long as a whole machine fits:
    /// with how many it counts, and which it names. Who gets one is fixed the first time, whoever is there
    /// when it is asked again.
    async fn hand_out(
        &mut self,
        name: &SessionName,
        id: MessageId,
        text: Text,
        content_type: Option<ContentType>,
        there: Vec<(usize, MachineKey, BTreeSet<SessionName>)>,
    ) -> Result<Result<Vec<(MachineKey, SessionName, Outcome)>, String>, StoreError> {
        let here = self.here();
        let mut copies = self.store.copies(name, id).await?;
        let delivered = if copies.is_empty() {
            let (own, sent_at_ms) = (self.key.machine_key(), now());
            let live = self.store.mailboxes().await?.into_iter();
            let others = live.filter(|(other, is_live)| *is_live && other != name);
            let mut all: Vec<_> = others.map(|(other, _)| (own, other)).collect();
            for (count, machine, sessions) in there {
                if all.len().saturating_add(count) <= BROADCAST_MAX {
                    all.extend(sessions.into_iter().map(|session| (machine, session)));
                }
            }
            if let Some(wrong) = self.not_now(&text).or(too_many(all.len())) {
                return Ok(Err(wrong));
            }
            if all.is_empty() {
                return Ok(Ok(Vec::new()));
            }
            let from_id = self.store.id_of(name).await?;
            // A session from before `bark/5` has made the id, and cannot read others than those.
            let is_older = id == id.for_older();
            let sign = |(to_machine, to)| {
                let id = MessageId::random();
                self.key.sign(Draft {
                    id: if is_older { id.for_older() } else { id },
                    from: name.clone(),
                    from_id,
                    to,
                    to_machine,
                    in_reply_to: None,
                    depth: 0,
                    broadcast: Some(Broadcast::Quiet),
                    no_hurry: false,
                    sent_at_ms,
                    content_type: content_type.clone(),
                    text: text.clone(),
                })
            };
            let messages: Vec<_> = all.into_iter().map(sign).collect();
            let expires_in = self.config.message_ttl.min(BROADCAST_TTL);
            let sent = self.store.send(&here, Some(id), &messages, expires_in);
            let delivered = sent.await?.delivered;
            let copy = |message: &Verified| {
                let message = message.message();
                (message.to_machine, message.to.clone(), message.id)
            };
            copies = messages.iter().map(copy).collect();
            delivered
        } else {
            self.store.deliver(&here).await
        };
        // From here on they are kept, so a failure must not say that nothing was done.
        self.delivered(delivered).await;
        let mut outcomes = Vec::new();
        for (machine, to, id) in copies {
            outcomes.push((machine, to, self.outcome(name, [id, id]).await));
        }
        Ok(Ok(outcomes))
    }

    /// Why nothing goes to all now, whoever is there.
    fn not_now(&self, text: &Text) -> Option<String> {
        if Instant::now() < self.settled {
            let why = "the node has just started, and sessions are still coming back: try again in a \
                few seconds";
            return Some(why.into());
        }
        self.too_long(text.as_str().len())
    }

    /// Of the first that was sent: its own copy, or the one it shares with another name of the mailbox. When
    /// it is asked again, the names may lead elsewhere than they did.
    async fn outcome(&mut self, from: &SessionName, ids: [MessageId; 2]) -> Outcome {
        for id in ids {
            let (state, reason) = match self.store.fate(from, id).await {
                Ok(Some(fate)) => fate,
                Ok(None) => continue,
                // It may have been sent.
                Err(error) => {
                    log(&error.to_string());
                    (Sent::Queued, None)
                }
            };
            return Outcome { id, state, reason };
        }
        // Its name led nowhere.
        Outcome {
            id: ids[0],
            state: Sent::Refused,
            reason: Some(Refusal::UnknownRecipient.into()),
        }
    }

    fn too_long(&self, length: usize) -> Option<String> {
        let longest = self.config.limits().message_bytes;
        (length > longest)
            .then(|| format!("the text has {length} bytes, and at most {longest} are allowed"))
    }

    /// The message to pass on, or why it cannot be.
    async fn held(
        &mut self,
        by: &SessionName,
        id: MessageId,
        in_reply_to: Option<MessageId>,
    ) -> Result<Result<Message, String>, StoreError> {
        if in_reply_to.is_some() {
            let why =
                "a message has `in_reply_to` or `forward`, not both: a forward answers nothing";
            return Ok(Err(why.into()));
        }
        let message = match self.store.to_pass_on(by, id).await? {
            Held::Waits(message) => *message,
            Held::Ended => {
                return Ok(Err(format!(
                    "the message {id} has ended, and its text is deleted then"
                )));
            }
            Held::Nowhere => {
                return Ok(Err(format!(
                    "no message {id} was listed in your mailbox, and only those can be forwarded"
                )));
            }
            Held::Several => {
                return Ok(Err(format!(
                    "more than one message in your mailbox has the id {id}, so which one is meant \
                     cannot be known"
                )));
            }
        };
        if files::has_any(&message) {
            return Ok(Err(format!(
                "the message {id} has files, and such a message cannot be forwarded. Send a message of your own, with \
                 a copy of them from your folder"
            )));
        }
        let (hops, most) = (message.hops() + 1, self.config.forward_hops_max);
        if hops > most {
            return Ok(Err(format!(
                "it would pass on a chain of {hops} forwards, and `forward_hops_max` here is {most}"
            )));
        }
        // What was changed on disk would only be refused where it goes.
        if message.clone().verify().is_err() {
            return Ok(Err(format!(
                "the message {id} was changed, so it is not passed on"
            )));
        }
        Ok(Ok(message))
    }

    /// Why a session is not there that has this name, in the words of `who`.
    async fn why_away(&self, name: &SessionName) -> Result<String, StoreError> {
        let absent = self.absent().await?;
        match absent.into_iter().find(|(its, _)| its == name) {
            Some((_, holder)) if self.closing.has_ended(holder) => Ok(format!("{name} is closed")),
            Some(_) => Ok(format!("{name} is not connected")),
            None => self.nowhere(name).await,
        }
    }

    /// Why a name on this machine leads nowhere.
    async fn nowhere(&self, name: &SessionName) -> Result<String, StoreError> {
        Ok(match self.store.closed_for(name).await? {
            Some(passed) => format!("the session {name} ended {}", before_now(passed)),
            None => format!("no session has the name {name}"),
        })
    }

    /// What will not work, said before a reply ends the message that it answers. `found` is where each of
    /// `to` leads.
    async fn wrong(
        &self,
        from: &SessionName,
        to: &[(SessionAddress, MessageId)],
        found: &[Option<(Target, MachineKey)>],
        paired: &[Paired],
        bytes: usize,
        in_reply_to: Option<MessageId>,
    ) -> Result<Option<String>, StoreError> {
        if to.is_empty() {
            return Ok(Some("it is for nobody".into()));
        }
        if let Some(reason) = self.too_long(bytes) {
            return Ok(Some(reason));
        }
        // In a list, a name that leads nowhere does not stop the others. But an answer ends the question,
        // so it goes to all or to nobody.
        let must_exist = to.len() == 1 || in_reply_to.is_some();
        let nowhere = found.iter().position(Option::is_none);
        if let Some(nowhere) = nowhere.filter(|_| must_exist) {
            let (to, _) = &to[nowhere];
            return Ok(Some(match &to.machine {
                Some(label) => format!("no machine with the name {label} is paired"),
                None => self.nowhere(&to.session).await?,
            }));
        }
        let Some(id) = in_reply_to else {
            return Ok(None);
        };
        let authors = self.store.authors(from, id).await?;
        if authors.is_empty() {
            return Ok(Some(format!("the inbox has not listed a message {id}")));
        }
        // Its label may name another machine by now.
        let own = self.key.machine_key();
        let is_gone = |author: &MachineKey| {
            *author != own && !paired.iter().any(|it| it.partner.machine == *author)
        };
        let there = to.iter().find(|(to, _)| to.machine.is_some());
        if there.is_some() && authors.iter().all(is_gone) {
            let why = "the message you answer came from a machine that is not paired any more, so \
                an answer cannot reach it. A machine of the same name now is another one";
            return Ok(Some(why.into()));
        }
        // Two machines used that id, and only where the reply goes tells which message it answers.
        let mut machines = found.iter().flatten().map(|(_, machine)| machine);
        if authors.len() > 1 && !machines.any(|machine| authors.contains(machine)) {
            let why = format!(
                "{} messages listed to you have that id, from different machines, and this goes to \
                 none of them, so bark cannot tell which one it answers. Send it to the sender of one, \
                 or without `in_reply_to`",
                authors.len()
            );
            return Ok(Some(why));
        }
        Ok(None)
    }

    /// Whether anybody changed the history of steps. It goes on in any case.
    async fn check(&mut self) -> Result<Checked, StoreError> {
        self.checked = None;
        let checked = self.store.check(&self.key.machine_key()).await?;
        if let Some(broken) = checked.broken {
            log(&format!("the history is broken: {broken}"));
        }
        self.checked = Some((Timestamp::now().as_millisecond(), checked.broken));
        Ok(checked)
    }

    async fn check_or_log(&mut self) {
        if let Err(error) = self.check().await {
            log(&format!("cannot check the history: {error}"));
        }
    }

    async fn tidy(&mut self) {
        // A session that was killed may leave its hook behind.
        let sessions = &self.sessions;
        let is_there = |woken: &Woken| match woken {
            Woken::Hook(process) => process.runs(),
            Woken::Server(session) => sessions.contains_key(session),
        };
        self.waiting.retain(|woken, _| is_there(woken));
        self.woken.retain(|woken, _| is_there(woken));
        self.hooked.retain(|process| process.runs());
        if let Err(error) = self.store.sweep().await {
            log(&error.to_string());
        }
        self.files.look();
        self.deliver_or_log().await;
    }

    async fn close_or_log(&mut self) {
        if let Err(error) = self.close_ended().await {
            log(&error.to_string());
        }
    }

    /// Closes the empty mailboxes of sessions that have ended.
    async fn close_ended(&mut self) -> Result<(), StoreError> {
        let absent = self.absent().await?;
        let due = self.closing.due(absent);
        self.store.close_empty(&due).await?;
        Ok(())
    }

    /// The mailboxes that no connected session has.
    async fn absent(&self) -> Result<Vec<(SessionName, Option<Holder>)>, StoreError> {
        let absent = self.store.absent().await?.into_iter();
        let absent = absent.map(|(name, its)| {
            let holder = its.and_then(|its| Holder::restored(&its));
            (name, holder)
        });
        Ok(absent.collect())
    }

    async fn paired(&self) -> Result<Vec<Machine>, StoreError> {
        let machine = |Paired {
                           label,
                           partner,
                           since,
                       }| Machine {
            label,
            since: Some(since),
            key: partner.machine,
            address: partner.address,
            is_connected: self
                .machines
                .as_ref()
                .is_some_and(|machines| machines.is_connected(&partner.link)),
            why: self
                .machines
                .as_ref()
                .and_then(|machines| machines.why(&partner.link)),
        };
        Ok(self
            .store
            .machines()
            .await?
            .into_iter()
            .map(machine)
            .collect())
    }

    fn no_link(&self) -> Reply {
        Reply::Rejected(format!(
            "this machine does not listen to others yet. Name the address that they reach it at in {}, \
             such as `listen = \"192.168.1.5\"`, and run `bark restart`",
            bark_client::shown::path(&self.config_file)
        ))
    }

    fn invite(&mut self, peer: Peer, label: MachineName, reply: oneshot::Sender<Reply>) {
        match &mut self.machines {
            Some(machines) => machines.invite(peer.number, label, &self.has_address, reply),
            None => drop(reply.send(self.no_link())),
        }
    }

    async fn join(
        &mut self,
        code: &PairingCode,
        label: MachineName,
        reply: oneshot::Sender<Reply>,
    ) {
        let code = match code.as_str().parse::<Code>() {
            Ok(code) => code,
            Err(wrong) => return drop(reply.send(Reply::Rejected(wrong.to_string()))),
        };
        // The other machine would believe that it is paired.
        match self.store.machines().await {
            Ok(paired) => {
                let is_same = |it: &Paired| it.partner.link == *code.key().as_bytes();
                let other = paired.iter().find(|it| (it.label == label) != is_same(it));
                if let Some(other) = other {
                    return drop(reply.send(Reply::Rejected(taken(&other.label, &label))));
                }
            }
            Err(error) => {
                log(&error.to_string());
                return drop(reply.send(Reply::Failed(error.to_string())));
            }
        }
        match &mut self.machines {
            Some(machines) => machines.join(code, label, reply),
            None => drop(reply.send(self.no_link())),
        }
    }

    async fn pairing(&mut self, event: machines::Event) {
        let event = match event {
            machines::Event::Ready(ready) => {
                for machine in ready {
                    // It may have been asked over a connection that is gone. Twice does no harm.
                    if self.asking.waits_for(&machine) {
                        self.tell(&machine, Frame::Who {});
                    }
                    if let Err(error) = self.pump(&machine).await {
                        log(&error.to_string());
                    }
                }
                return;
            }
            machines::Event::Heard(machine, frame) => {
                if let Err(error) = self.heard(machine, frame).await {
                    log(&error.to_string());
                    // It offers everything again over a new connection.
                    if let Some(machines) = &mut self.machines {
                        machines.hang_up(&machine);
                    }
                }
                return;
            }
            machines::Event::Gives(machine, giving) => {
                return self.is_asked_for(machine, *giving).await;
            }
            event => event,
        };
        let Some(machines) = &mut self.machines else {
            return;
        };
        match event {
            machines::Event::Ready(_) | machines::Event::Heard(..) | machines::Event::Gives(..) => {
            }
            machines::Event::Again => match self.store.machines().await {
                Ok(paired) => machines.listen(&paired).await,
                Err(error) => log(&error.to_string()),
            },
            machines::Event::Opened {
                number,
                port,
                only,
                reply,
            } => {
                let label = machines.is_for(number);
                let answer = match (port, label) {
                    (Ok(port), Some(label)) => {
                        let code = port.code();
                        match self.store.invite(label, code.secret().as_bytes()).await {
                            Ok(()) => Reply::Invited(machines.invited(port, only)),
                            Err(error) => {
                                log(&error.to_string());
                                machines.close(port, only);
                                Reply::Failed(error.to_string())
                            }
                        }
                    }
                    (Ok(port), None) => {
                        machines.close(port, only);
                        Reply::Rejected("there is a newer invite".into())
                    }
                    (Err(why), _) => Reply::Rejected(why.to_string()),
                };
                let _ = reply.send(answer);
            }
            machines::Event::Asked(ask) => {
                let (own, its) = (self.key.machine_key(), ask.partner());
                let secret = ask.secret().as_bytes();
                let pairing = self.store.spend(&own, secret, &partner(&its)).await;
                let hint = match pairing {
                    Ok(Pairing::Done { before }) => {
                        machines.pair(before, &its);
                        return machines.accept(ask);
                    }
                    Ok(Pairing::WrongSecret | Pairing::TooOld) => None,
                    Ok(Pairing::Used) => {
                        Some("another machine tried the code too, and was turned away".into())
                    }
                    Ok(Pairing::Itself) => Some(ITSELF.into()),
                    Ok(Pairing::Taken(label)) => Some(format!(
                        "the machine that has the code was turned away: {label} is paired already. If \
                         it is the same one, end that with `bark unpair {label}` and let it join again"
                    )),
                    Err(error) => {
                        log(&error.to_string());
                        Some(error.to_string())
                    }
                };
                ask.refuse();
                if let Some(hint) = hint {
                    machines.hint(hint);
                }
            }
            machines::Event::Answered {
                number,
                is_confirmed,
            } => {
                if machines.answered(number, is_confirmed) {
                    self.end_invite().await;
                }
            }
            machines::Event::Over(why) => {
                machines.over(why);
                self.end_invite().await;
            }
            machines::Event::Joined {
                label,
                joined,
                at,
                reply,
            } => {
                let answer = match joined {
                    Ok(joined) => self.joined(label, joined).await,
                    Err(JoinError::Link(LinkError::Silent)) => Reply::Rejected(format!(
                        "there is no answer from {at}. Either the code is used or too old, or a \
                         firewall there is in the way. Then open UDP port {} in it, or invite from this \
                         machine and join from that one",
                        at.port()
                    )),
                    Err(why) => Reply::Rejected(why.to_string()),
                };
                let _ = reply.send(answer);
            }
        }
    }

    /// The other machine has stored the pairing, and waits to hear that this one has too.
    async fn joined(&mut self, label: MachineName, joined: Joined) -> Reply {
        let (own, its) = (self.key.machine_key(), joined.partner());
        let why = match self.store.pair(&own, &label, &partner(&its)).await {
            Ok(Pairing::Done { before }) => {
                if let Some(machines) = &mut self.machines {
                    machines.pair(before, &its);
                    machines.confirm(joined);
                }
                return Reply::Paired {
                    label,
                    key: its.machine,
                    is_confirmed: true,
                };
            }
            Ok(Pairing::Taken(other)) => taken(&other, &label),
            Ok(_) => ITSELF.into(),
            Err(error) => {
                log(&error.to_string());
                error.to_string()
            }
        };
        Reply::Rejected(format!(
            "{why}. The other machine believes that it is paired: end that there with `bark unpair`"
        ))
    }

    async fn end_invite(&mut self) {
        if let Err(error) = self.store.invite_ended().await {
            log(&error.to_string());
        }
    }

    /// This machine, as the store delivers to it.
    fn here(&self) -> Here {
        Here {
            machine: self.key.machine_key(),
            limits: self.config.limits(),
            hops_max: self.config.forward_hops_max,
        }
    }

    async fn deliver_or_log(&mut self) {
        let here = self.here();
        let delivered = self.store.deliver(&here).await;
        self.delivered(delivered).await;
    }

    /// The store has handed over what is for this machine, or could not. Then it is still in the database, and is
    /// tried again later. Now the other machines get what is for them, and the sessions hear that there is mail.
    async fn delivered(&mut self, delivered: Result<(), StoreError>) {
        if let Err(error) = delivered {
            log(&error.to_string());
        }
        let connected = self.machines.as_ref().map(Machines::connected);
        for machine in connected.unwrap_or_default() {
            if let Err(error) = self.pump(&machine).await {
                log(&error.to_string());
            }
        }
        self.wake().await;
    }

    /// Sends a machine what waits for it, as far as there is room on its connection.
    async fn pump(&mut self, machine: &MachineKey) -> Result<(), StoreError> {
        let Some(machines) = &mut self.machines else {
            return Ok(());
        };
        let Some(line) = machines.line(machine) else {
            return Ok(());
        };
        // One with files that has ended here gets no answer: the other machine hears that when it asks for them.
        if let Some(id) = line.with_files
            && !matches!(self.store.to_give(machine, id).await?, ToGive::Files { .. })
        {
            line.with_files = None;
            line.messages.remove(&id);
        }
        let mut frames = Vec::new();
        let (sent, room) = (
            line.messages.len(),
            AT_ONCE.saturating_sub(line.messages.len()),
        );
        let offered = self.store.offered(machine, at_most(sent + AT_ONCE)).await?;
        let flows = line
            .with_files
            .is_some_and(|id| line.messages.contains(&id));
        // An id other than the message's would never be answered.
        let new: Vec<_> = offered
            .into_iter()
            .filter(|it| !line.messages.contains(&it.id) && !line.full.contains(&it.id))
            .filter(|it| it.message.id == it.id)
            // They come one after the other. Which one is first can change while another is on its way.
            .filter(|it| !flows || it.message.files.is_empty())
            .take(room)
            .collect();
        for offer in new {
            line.messages.insert(offer.id);
            if !offer.message.files.is_empty() {
                line.with_files = Some(offer.id);
            }
            let (expires_in, signed) = (offer.expires_in, Box::new(offer.message));
            frames.push(Frame::Message { expires_in, signed });
        }
        let (sent, room) = (
            line.receipts.len(),
            AT_ONCE.saturating_sub(line.receipts.len()),
        );
        let receipts = self
            .store
            .receipts(machine, at_most(sent + AT_ONCE))
            .await?;
        let new: Vec<_> = receipts
            .into_iter()
            .filter(|it| !line.receipts.contains(&it.id))
            .take(room)
            .collect();
        for Receipt { id, end } in new {
            line.receipts.insert(id);
            frames.push(Frame::Receipt { id, end });
        }
        for frame in frames {
            machines.send(machine, frame);
        }
        Ok(())
    }

    /// Answers now, or once the paired machines have said who is there.
    async fn ask_machines(&mut self, what: What) {
        let paired = match self.store.machines().await {
            Ok(paired) => paired,
            Err(error) => {
                log(&error.to_string());
                return drop(what.reply().send(Reply::Failed(error.to_string())));
            }
        };
        let connected = self.machines.as_ref().map(Machines::connected);
        let connected = connected.unwrap_or_default();
        let other = |machine, label, said| Other {
            machine,
            label,
            said,
            is_new: false,
        };
        let paired = paired.into_iter();
        let paired = paired.filter(|it| what.is_about(&it.partner.machine));
        let machines = paired.map(|Paired { label, partner, .. }| {
            let machine = partner.machine;
            if !connected.contains(&machine) {
                return other(machine, label, Elsewhere::NotConnected);
            }
            if !self.asking.waits_for(&machine) {
                self.tell(&machine, Frame::Who {});
            }
            other(machine, label, Elsewhere::Silent)
        });
        let machines = machines.collect();
        let done = self.asking.add(Asked { what, machines });
        self.have_heard(done).await;
    }

    /// These know who is there now, as far as it was said in time.
    async fn have_heard(&mut self, asked: Vec<Asked>) {
        for Asked { what, machines } in asked {
            match what {
                What::Who { knows_ids, reply } => {
                    let machines = machines.into_iter().map(|it| match knows_ids {
                        true => (it.label, it.said),
                        false => (it.label, it.said.without_ids()),
                    });
                    // Nobody may be there any more.
                    let _ = reply.send(Reply::Elsewhere(machines.collect()));
                }
                What::ToAll(all) => self.reach(all, machines).await,
                What::NewOwners(asked) => asked.answer(&machines),
            }
        }
    }

    /// Answers now, or once the paired machines that it is about have said who is there.
    async fn new_owners(&mut self, writers: Vec<Writer>, reply: oneshot::Sender<Reply>) {
        let own = self.key.machine_key();
        let (here, elsewhere): (Vec<_>, Vec<_>) = writers
            .into_iter()
            .partition(|(machine, ..)| *machine == own);
        let mut known = Vec::new();
        for writer in here {
            match self.store.id_of(&writer.1).await {
                Ok(Some(now)) if now != writer.2 => known.push(writer),
                Ok(_) => {}
                Err(error) => {
                    log(&error.to_string());
                    return drop(reply.send(Reply::Failed(error.to_string())));
                }
            }
        }
        let asked = NewOwners {
            known,
            elsewhere,
            reply,
        };
        self.ask_machines(What::NewOwners(asked)).await;
    }

    async fn mailboxes(&self) -> Result<Vec<(SessionName, Presence, MailboxId)>, StoreError> {
        let all = self.store.with_ids().await?.into_iter();
        let all = all.map(|(name, id)| {
            let presence = self.presence(&name);
            (name, presence, id)
        });
        Ok(all.collect())
    }

    /// The sessions of this machine, for another one.
    async fn sessions(&self) -> Result<Frame, StoreError> {
        let mut sessions = self.mailboxes().await?;
        sessions.sort_by_key(|(_, presence, _)| *presence);
        let more = sessions.len().saturating_sub(SESSIONS_MAX);
        sessions.truncate(SESSIONS_MAX);
        let more = u32::try_from(more).unwrap_or(u32::MAX);
        Ok(Frame::Sessions { sessions, more })
    }

    /// What a machine says. Each answer may come twice, or late, or over a connection that was
    /// replaced: the store's steps change nothing then.
    async fn heard(&mut self, machine: MachineKey, frame: Frame) -> Result<(), StoreError> {
        let own = self.key.machine_key();
        match frame {
            Frame::Message { expires_in, signed } => {
                let id = signed.id;
                let received = match signed.verify() {
                    Ok(message) if message.message().hops() > self.config.forward_hops_max => {
                        Received::Refused(Refusal::TooDeep)
                    }
                    Ok(message) if files::has_any(message.message()) => {
                        let answer = self.takes_files(machine, message, expires_in).await?;
                        if let Some(answer) = answer {
                            self.tell(&machine, answer);
                        }
                        return Ok(());
                    }
                    Ok(message) => {
                        let limits = self.config.limits();
                        let received = self
                            .store
                            .receive(&own, &machine, &message, expires_in, &limits);
                        received.await?
                    }
                    Err(why) => Received::Refused(why.into()),
                };
                let answer = match received {
                    Received::Accepted => Frame::Accepted { id },
                    Received::Refused(reason) => {
                        if reason == Refusal::BadSignature {
                            self.handed_on(&machine, id);
                        }
                        Frame::Refused { id, reason }
                    }
                };
                self.tell(&machine, answer);
                self.wake().await;
            }
            Frame::Accepted { id } => {
                self.store.accepted(&machine, id).await?;
                self.gives.over(&machine, id);
                self.answered(&machine, |line| line.messages.remove(&id));
                self.pump(&machine).await?;
            }
            Frame::Refused { id, reason } => {
                self.store.refused(&machine, id, reason).await?;
                match (reason.is_retryable(), &mut self.machines) {
                    (true, Some(machines)) => machines.later(&machine, id),
                    _ => {
                        self.gives.over(&machine, id);
                        self.answered(&machine, |line| line.messages.remove(&id));
                    }
                }
                self.pump(&machine).await?;
            }
            Frame::Receipt { id, end } => {
                self.store.ended(&machine, Receipt { id, end }).await?;
                self.gives.over(&machine, id);
                self.tell(&machine, Frame::Confirmed { id });
            }
            Frame::Confirmed { id } => {
                self.store.confirmed(&machine, id).await?;
                self.answered(&machine, |line| line.receipts.remove(&id));
                self.pump(&machine).await?;
            }
            Frame::Who {} => {
                let sessions = self.sessions().await?;
                self.tell(&machine, sessions);
            }
            Frame::Sessions { mut sessions, more } => {
                // Whatever it says, an agent gets no endless list.
                let cut = sessions.len().saturating_sub(SESSIONS_MAX);
                sessions.truncate(SESSIONS_MAX);
                let more = more.saturating_add(u32::try_from(cut).unwrap_or(u32::MAX));
                let said = Elsewhere::Mailboxes {
                    mailboxes: sessions,
                    more,
                };
                let since = self.machines.as_ref().and_then(|it| it.since(&machine));
                let is_new = since.is_some_and(|it| it.elapsed() < self.others_settle_in);
                let done = self.asking.heard(&machine, &said, is_new);
                self.have_heard(done).await;
            }
        }
        Ok(())
    }

    /// At most one line a minute for each machine, so that one cannot fill the log.
    fn handed_on(&mut self, machine: &MachineKey, id: MessageId) {
        let now = Instant::now();
        if self.quiet.get(machine).is_some_and(|until| now < *until) {
            return;
        }
        self.quiet.insert(*machine, now + QUIET);
        log(&format!(
            "machine {machine} handed over message {id}, which it did not sign for this machine, or not \
             at all. It was refused. Further ones are not logged for a minute"
        ));
    }

    fn tell(&mut self, machine: &MachineKey, frame: Frame) {
        if let Some(machines) = &mut self.machines {
            machines.send(machine, frame);
        }
    }

    fn answered(
        &mut self,
        machine: &MachineKey,
        done: impl FnOnce(&mut crate::line::Line) -> bool,
    ) {
        if let Some(line) = self.machines.as_mut().and_then(|it| it.line(machine)) {
            done(line);
        }
    }
}

/// Why a broadcast does not reach a machine, or maybe not all of it. `other` is what it said, unless
/// the broadcast was sent before.
fn missed_by(other: Option<&Other>, gets_it: bool) -> Option<Missed> {
    let runs = |all: &[(_, Presence, _)]| all.iter().any(|(_, is, _)| *is != Presence::Away);
    let is_new = other.is_some_and(|it| it.is_new);
    match other.map(|it| &it.said) {
        Some(Elsewhere::Mailboxes { mailboxes, .. }) if !gets_it && runs(mailboxes) => {
            Some(Missed::TooMany)
        }
        None => Some(Missed::Unknown),
        _ if is_new => Some(Missed::JustConnected),
        _ if gets_it => None,
        Some(Elsewhere::Mailboxes { .. } | Elsewhere::Sessions { .. }) => Some(Missed::NoSession),
        Some(Elsewhere::NotConnected) => Some(Missed::NotConnected),
        Some(Elsewhere::Silent) => Some(Missed::Silent),
    }
}

/// Why a broadcast does not go to this many sessions.
fn too_many(count: usize) -> Option<String> {
    (count > BROADCAST_MAX).then(|| {
        format!(
            "that would reach {count} sessions, and at most {BROADCAST_MAX} are allowed. You can name \
             some of them instead, but a message to names wakes them"
        )
    })
}

/// Where the copies of a message go. Two names may lead to one mailbox here.
#[derive(PartialEq, Eq)]
enum Target {
    Here(i64),
    There(Box<(MachineKey, SessionName)>),
}

fn at_most(number: usize) -> u32 {
    u32::try_from(number).unwrap_or(u32::MAX)
}

fn partner(its: &bark_link::Partner) -> Partner {
    Partner {
        machine: its.machine,
        link: *its.link.as_bytes(),
        address: its.address,
    }
}

/// Of the machine `other`, which is not the one that should get the name `label` now.
fn taken(other: &MachineName, label: &MachineName) -> String {
    match other == label {
        true => format!(
            "another machine is paired as {label}. Take another name, or end that with `bark unpair \
             {label}`"
        ),
        false => format!(
            "that machine is paired already, as {other}. To change its name, end that with `bark \
             unpair {other}` on both"
        ),
    }
}

/// Reads one request after the other. It never waits for a client while it keeps others waiting.
async fn serve(stream: UnixStream, number: u64, node: mpsc::Sender<Event>) {
    if let Err(reason) = check(&stream) {
        return log(&format!("refused a connection: {reason}"));
    }
    let peer = Peer {
        number,
        pid: stream.peer_cred().ok().and_then(|peer| peer.pid()),
    };
    let (read, mut write) = stream.into_split();
    let mut read = BufReader::new(read);
    let mut asked = Vec::new();
    let mut is_unheard = false;
    let mut says_heard = false;
    loop {
        asked.clear();
        let more = (&mut read)
            .take(FRAME_MAX as u64)
            .read_until(b'\n', &mut asked)
            .await;
        // It closed the connection and had not read the last answer.
        is_unheard |= more.is_err();
        // Without its end a request may be only the first part of one.
        let whole = asked.last() == Some(&b'\n');
        let too_long = !whole && asked.len() == FRAME_MAX;
        if more.is_err() || !(whole || too_long && skip_line(&mut read).await) {
            break;
        }
        let reply = match serde_json::from_slice(&asked) {
            _ if too_long => Reply::Rejected("the request is too long".into()),
            Ok(request) => {
                let (reply, answer) = oneshot::channel();
                let waits = matches!(
                    request,
                    Request::Wait { .. }
                        | Request::WaitForMail
                        | Request::WaitForNewestMail
                        | Request::NothingWakes(_)
                        | Request::GaveUp { .. }
                ) || request.pairs();
                // A broadcast is not sent for whoever has left, and neither are files.
                let may_leave =
                    waits || matches!(request, Request::ToAll { .. } | Request::SendFiles { .. });
                is_unheard = waits;
                says_heard = matches!(
                    request,
                    Request::WaitForMail
                        | Request::WaitForNewestMail
                        | Request::Wait {
                            says_heard: true,
                            ..
                        }
                );
                if node
                    .send(Event::Asked(peer, Box::new(request), reply))
                    .await
                    .is_err()
                {
                    return;
                }
                tokio::select! {
                    answer = answer => match answer {
                        Ok(reply) => reply,
                        Err(_) => break,
                    },
                    // It may take days, and nobody else would notice that the hook is gone.
                    () = closed(&mut read), if may_leave => break,
                }
            }
            // It may quote the request, so only where it went wrong.
            Err(error) => Reply::Failed(format!("{NOT_KNOWN} (column {})", error.column())),
        };
        if write.write_all(&line(&reply)).await.is_err() {
            break;
        }
        is_unheard = says_heard;
    }
    let _ = node.send(Event::Gone(number, is_unheard)).await;
}

/// Ready when the other side has closed the connection, unless it sent something more before.
async fn closed(read: &mut (impl AsyncBufRead + Unpin)) {
    if let Ok([_, ..]) = read.fill_buf().await {
        std::future::pending().await
    }
}

/// How many messages each one wrote, in the order of their first.
fn count(senders: impl Iterator<Item = String>) -> Vec<(String, usize)> {
    let mut counted: Vec<(String, usize)> = Vec::new();
    for session in senders {
        match counted.iter_mut().find(|(name, _)| *name == session) {
            Some((_, number)) => *number += 1,
            None => counted.push((session, 1)),
        }
    }
    counted
}

/// Reads up to the end of a line without keeping it. `false` if there is none.
async fn skip_line(read: &mut (impl AsyncBufRead + Unpin)) -> bool {
    loop {
        let Ok(part) = read.fill_buf().await else {
            return false;
        };
        let end = part.iter().position(|byte| *byte == b'\n');
        let length = end.map_or(part.len(), |end| end + 1);
        read.consume(length);
        if end.is_some() || length == 0 {
            return end.is_some();
        }
    }
}

/// Whether a node works with the data of these folders, also one of another version.
pub fn is_in_use(folders: &Folders) -> bool {
    let lock = File::open(folders.data.join(LOCK));
    lock.is_ok_and(|lock| matches!(lock.try_lock(), Err(TryLockError::WouldBlock)))
}

fn lock(folder: &Path) -> Result<File, NodeError> {
    let path = folder.join(LOCK);
    let failed = |source| NodeError::Io {
        path: path.clone(),
        source,
    };
    let file = open_private(&path).map_err(failed)?;
    match file.try_lock() {
        Ok(()) => Ok(file),
        Err(TryLockError::WouldBlock) => Err(NodeError::Running(path)),
        Err(TryLockError::Error(source)) => Err(failed(source)),
    }
}

/// Only with the lock: the old socket belongs to a node that is gone.
fn listen(socket: &Path) -> io::Result<UnixListener> {
    match fs::remove_file(socket) {
        Err(error) if error.kind() != ErrorKind::NotFound => return Err(error),
        _ => {}
    }
    let listener = UnixListener::bind(socket)?;
    fs::set_permissions(socket, fs::Permissions::from_mode(0o600))?;
    Ok(listener)
}

fn now() -> u64 {
    let passed = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH);
    passed.map_or(0, |passed| passed.as_millis() as u64)
}
