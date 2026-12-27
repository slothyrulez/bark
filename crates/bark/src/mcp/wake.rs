//! Wakes a session whose agent program has no hook that waits for mail. The server asks the node, on a second
//! connection, to say when mail has come that the session was not told about. Then the extension of the agent
//! program wakes the session: only that knows how. Whether it does, the extension says once, before anything
//! waits.

use std::io;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use bark_node::{AgentName, Client, NOT_KNOWN, Reply, Request, Unwoken, is_uuid};
use rmcp::model::RequestId;
use serde_json::{Map, Value};
use tokio::signal::unix::{SignalKind, signal};
use tokio::sync::watch::{Receiver, Sender};
use tokio::sync::{Mutex, MutexGuard};
use tokio::time::{Instant, sleep, sleep_until, timeout};

use super::{AGAIN, PAUSE, Said, Session, watch};
use crate::agents;
use crate::extension::{self, Woke};

/// Between two times that an extension is started that said "not yet" or nothing in time.
const NOT_YET: Duration = Duration::from_secs(60);
/// So often the extension is started for the same mail when it says that, and once more after a later call: each of them
/// may have put a line into the session, and that is a turn that the user pays for.
const WAKES: u32 = 3;
/// So often in a row it may say nothing in time and is asked again by itself: a computer is busy for minutes, not
/// for ever, and one that always hangs is not to be started for as long as the session is open. After that a later
/// call is needed, as when it says "not yet".
const SILENCES: u32 = 10;

/// One of the two questions to the extension: whether it would wake the session, and to wake it.
type Question = fn(&str, Option<&str>, &dyn Fn() -> bool) -> Woke;

/// From which conversation the tool calls of this session came, for an agent program whose calls say that.
#[derive(Default)]
enum Thread {
    #[default]
    NoCall,
    One(String),
    /// A call named none, or two named different ones: which one to wake would be a guess.
    Unsure,
}

/// What the tools and the session tell the one that waits for mail.
#[derive(Default)]
pub struct Seen {
    started: AtomicBool,
    /// The last call of a tool, by an agent program that bark knows. One call may ask the node more than once.
    called: Sender<Option<RequestId>>,
    thread: Sender<Thread>,
    /// Each time that the session has listed its inbox.
    listed: Sender<()>,
    /// The handshake said that hooks wake this session. Not whether they do.
    hooks: Sender<bool>,
    /// The node said that one of them has reported. That holds for as long as this runs, also for a later node.
    hooked: AtomicBool,
    /// Each time that the session has got a mailbox, again or another one.
    entered: Sender<()>,
    /// The server ends: what the extension is doing for it ends too.
    ending: Arc<AtomicBool>,
    /// Held while the extension is asked, and until the node has heard that it was.
    asking: Mutex<()>,
}

impl Seen {
    /// A tool was called, with this in `_meta`.
    pub fn called(&self, agent: &Said, meta: &Map<String, Value>) {
        let Some(key) = agent
            .get()
            .and_then(Option::as_ref)
            .and_then(agents::thread)
        else {
            return;
        };
        // The text of somebody else, which goes on as an argument to a program: only in this form.
        let named = meta.get(key).and_then(Value::as_str);
        let named = named.filter(|named| is_uuid(named));
        self.thread.send_if_modified(|thread| {
            *thread = match (&*thread, named) {
                (Thread::NoCall, Some(named)) => Thread::One(named.to_owned()),
                (Thread::One(one), Some(named)) if one == named => return false,
                _ => Thread::Unsure,
            };
            true
        });
    }

    /// Ready once it is not certain which conversation this is. That does not change again.
    async fn unsure(&self) {
        let mut thread = self.thread.subscribe();
        // The sender is in here, so this does not fail.
        let _ = thread.wait_for(|its| matches!(its, Thread::Unsure)).await;
    }

    /// The first handshake has said which agent program it is.
    pub fn is(&self, agent: &AgentName) {
        self.hooks.send_replace(agents::hooks(agent));
    }

    /// For a session that somebody uses: tells the node that nothing wakes it, unless hooks do and one of them
    /// has reported. Over this connection, as long as it is there. Ready when there is nothing more to say.
    pub async fn says_that_no_hook_came(&self, node: &mut Client) {
        if self.hooked.load(Ordering::Relaxed) {
            return;
        }
        let mut hooks = self.hooks.subscribe();
        tokio::select! {
            // The sender is in here, so this does not fail.
            _ = hooks.wait_for(|has| *has) => {}
            () = node.closed() => return,
        }
        let mut entered = self.enters();
        if nothing_wakes(node, Unwoken::NoHook, &mut entered).await {
            self.hooked.store(true, Ordering::Relaxed);
        }
    }

    pub fn listed(&self) {
        self.listed.send_replace(());
    }

    pub fn entered(&self) {
        self.entered.send_replace(());
    }

    /// Tells each time from now on that the session has got a mailbox.
    pub fn enters(&self) -> Receiver<()> {
        self.entered.subscribe()
    }

    /// The server ends. Ready when nothing that the extension was started for runs any more. It is killed, so
    /// that is a matter of milliseconds, and what does not end by that is not waited for.
    pub async fn end(&self) {
        self.ending.store(true, Ordering::Relaxed);
        if let Ok(asking) = timeout(Duration::from_secs(1), self.asking.lock()).await {
            // It is never given back. The process runs on for a moment, and an extension that was started in it
            // would be left behind: whoever wants to start one waits for this, until the process is gone.
            std::mem::forget(asking);
        }
    }

    /// After each tool call. It starts the one that waits for mail the first time: before that, the session has no
    /// mailbox, and an agent program that names the conversation has not named it.
    pub fn start(self: &Arc<Self>, session: &Arc<Mutex<Session>>, agent: &Said, call: &RequestId) {
        let Some(agent) = agent.get().cloned().flatten() else {
            return;
        };
        self.called.send_if_modified(|last| {
            let is_new = last.as_ref() != Some(call);
            if is_new {
                *last = Some(call.clone());
            }
            is_new
        });
        if !self.started.swap(true, Ordering::Relaxed) {
            tokio::spawn(wait(Arc::clone(self), Arc::clone(session), agent));
        }
    }

    /// What the extension gets as `--thread`. `Err` when the agent program names conversations, and it is not
    /// certain which one this is: then nobody is woken.
    fn thread(&self, agent: &AgentName) -> Result<Option<String>, ()> {
        if agents::thread(agent).is_none() {
            return Ok(None);
        }
        match &*self.thread.borrow() {
            Thread::One(one) => Ok(Some(one.clone())),
            Thread::NoCall | Thread::Unsure => Err(()),
        }
    }

    /// Asks the extension, off the thread that serves the tools: it may take seconds. Only while `asking` is
    /// held. `None` when it was not asked, or was cut off because the server ends.
    async fn asks(&self, agent: &AgentName, question: Question) -> Option<Woke> {
        let thread = self.thread(agent).ok()?;
        let (agent, ending) = (agent.as_str().to_owned(), Arc::clone(&self.ending));
        let asked = tokio::task::spawn_blocking(move || {
            let goes_on = || !ending.load(Ordering::Relaxed);
            question(&agent, thread.as_deref(), &goes_on)
        });
        match asked.await.unwrap_or(Woke::No) {
            Woke::No | Woke::NotYet | Woke::Silent if self.ending.load(Ordering::Relaxed) => None,
            woke => Some(woke),
        }
    }
}

/// For as long as the server runs: has the extension wake the session, and tells the node when that is over.
async fn wait(seen: Arc<Seen>, session: Arc<Mutex<Session>>, agent: AgentName) {
    let is_off = wakes_while_it_can(&seen, &session, &agent).await;
    // Of a session that hooks wake, this one knows only that its user turned that off.
    if agents::hooks(&agent) && !is_off {
        return;
    }
    while !seen.ending.load(Ordering::Relaxed) {
        let mut entered = seen.enters();
        let mut node = watch(&session).await;
        if nothing_wakes(&mut node, Unwoken::Extension, &mut entered).await {
            // Something waits for mail now: its user has turned waking on again.
            return;
        }
        node.closed().await;
        sleep(AGAIN).await;
    }
}

/// Until the extension does not wake, or says that waking is turned off, or it is not certain any more which
/// conversation this is. `true` when it was asked whether it would, and said that its user turned that off.
async fn wakes_while_it_can(
    seen: &Arc<Seen>,
    session: &Arc<Mutex<Session>>,
    agent: &AgentName,
) -> bool {
    let mut called = seen.called.subscribe();
    let mut waiter = Waiter::new(seen, session);
    let mut minds_signals = false;
    let mut silences = 0;
    loop {
        called.borrow_and_update();
        let asking = seen.asking.lock().await;
        let would = seen.asks(agent, extension::would_wake).await;
        drop(asking);
        let mut last = Instant::now();
        let needs_a_call = match would {
            Some(Woke::Yes) => {
                if !minds_signals && ends_on_signals(seen).is_err() {
                    return false;
                }
                minds_signals = true;
                silences = 0;
                match waiter.wakes(seen, agent).await {
                    Some(unanswered) => last = unanswered,
                    None => return false,
                }
                false
            }
            // What it needs comes from the session, and one that calls nothing does nothing.
            Some(Woke::NotYet) => true,
            Some(Woke::Silent) => {
                silences += 1;
                silences >= SILENCES
            }
            Some(Woke::Off) => return true,
            Some(Woke::No) | None => return false,
        };
        let pause = async {
            sleep_until(last + NOT_YET).await;
            if needs_a_call {
                // Any call since it was asked counts. The sender is in `seen`, so this does not fail.
                let _ = called.changed().await;
            }
        };
        tokio::select! {
            () = pause => {}
            () = stays(session) => {}
        }
    }
}

/// Keeps the session in its mailbox while nothing waits for its mail, also when the node is started again. It does not
/// end.
async fn stays(session: &Mutex<Session>) {
    loop {
        watch(session).await.closed().await;
        sleep(AGAIN).await;
    }
}

/// What an extension does for the session must end with it, also when the agent program ends that with a
/// signal. Such a signal ends a process that does not ask for it. So only a server that wakes asks: whoever
/// started another one may have had it ignore them.
fn ends_on_signals(seen: &Arc<Seen>) -> io::Result<()> {
    let mut terminate = signal(SignalKind::terminate())?;
    let mut interrupt = signal(SignalKind::interrupt())?;
    let mut hangup = signal(SignalKind::hangup())?;
    let seen = Arc::clone(seen);
    tokio::spawn(async move {
        let signal = tokio::select! {
            _ = terminate.recv() => SignalKind::terminate(),
            _ = interrupt.recv() => SignalKind::interrupt(),
            _ = hangup.recv() => SignalKind::hangup(),
        };
        seen.end().await;
        // Not by returning: what reads the input would hold the process until the agent program closes that.
        // It ends as a shell says that such a signal ended a program.
        std::process::exit(128 + signal.as_raw_value());
    });
    Ok(())
}

/// Tells the node this about the session, for as long as the connection is there. `true` once the node has said
/// that a hook has reported.
async fn nothing_wakes(node: &mut Client, why: Unwoken, entered: &mut Receiver<()>) -> bool {
    loop {
        entered.borrow_and_update();
        match node.ask(&Request::NothingWakes(why)).await {
            Ok(Reply::Noted) => return true,
            // An older node. The one that comes after it hears it too.
            Ok(Reply::Failed(said)) if said.starts_with(NOT_KNOWN) => return false,
            // For the node the session has no mailbox now, or a newer connection has said it.
            Ok(Reply::Replaced | Reply::Failed(_)) if may_ask_again(node, entered).await => {}
            Ok(_) | Err(_) => return false,
        }
    }
}

/// Waits until the session has got a mailbox again, or for a while. `false` when this node is gone.
async fn may_ask_again(node: &mut Client, entered: &mut Receiver<()>) -> bool {
    tokio::select! {
        _ = entered.changed() => true,
        () = sleep(PAUSE) => true,
        () = node.closed() => false,
    }
}

/// Waits for mail that the session was not told about, and has the extension wake the session.
struct Waiter {
    session: Arc<Mutex<Session>>,
    /// The second connection, while there is one.
    node: Option<Client>,
    listed: Receiver<()>,
    entered: Receiver<()>,
    called: Receiver<Option<RequestId>>,
    /// The session was woken and has not listed its inbox since. It is not woken again before: it knows that
    /// there is mail, and what comes meanwhile is in the same list.
    knows: bool,
    /// How often the extension was started for the mail that the node tells, and did not say what became of it: whether
    /// it said "not yet" or nothing, the session may have been told or not. The node may be another one meanwhile.
    unanswered: u32,
    /// When the last of them ended.
    last: Instant,
    /// For mail that counts as told after all of them. If the session has not listed since and calls something, it
    /// is woken once more: nobody else tells it of that mail.
    one_more: bool,
}

/// What comes after mail that the session was woken for.
enum Next {
    /// More mail, or the same from another node.
    Mail,
    /// The extension did not say what became of it. It has to say anew whether it wakes.
    Asks,
}

/// What a session does in the minute between two wakes.
enum Meanwhile {
    /// Nothing that says that it knows of its mail.
    Nothing,
    Listed,
    /// The node is gone. The next one tells of the same mail.
    NodeGone,
}

impl Waiter {
    fn new(seen: &Seen, session: &Arc<Mutex<Session>>) -> Self {
        Self {
            session: Arc::clone(session),
            node: None,
            listed: seen.listed.subscribe(),
            entered: seen.enters(),
            called: seen.called.subscribe(),
            knows: false,
            unanswered: 0,
            last: Instant::now(),
            one_more: false,
        }
    }

    /// Has the extension wake the session each time that mail has come. It ends when the extension did not say what became
    /// of that, with when it ended the last time: then it has to say anew whether it wakes. `None` if it wakes no more.
    async fn wakes(&mut self, seen: &Seen, agent: &AgentName) -> Option<Instant> {
        loop {
            let (mut listed, mut called) = (self.listed.clone(), self.called.clone());
            let (unanswered, one_more) = (self.unanswered > 0, self.one_more);
            // With the connection, what `who` says of the session ends: that a message wakes it.
            let node = tokio::select! {
                biased;
                () = seen.unsure() => return None,
                // While no node was there. The senders are in `seen`, so these do not fail.
                _ = listed.changed(), if unanswered || one_more => {
                    self.listed.borrow_and_update();
                    self.is_over();
                    match unanswered {
                        true => return Some(self.last),
                        false => continue,
                    }
                }
                node = self.mail() => Some(node),
                _ = called.changed(), if one_more => None,
            };
            self.one_more = false;
            // Only a list from after this has that mail in it.
            self.listed.borrow_and_update();
            match node {
                Some(node) => match self.tells(seen, agent, node).await? {
                    Next::Mail => {}
                    Next::Asks => return Some(self.last),
                },
                // For the node this mail is told.
                None => match self.wake(seen, agent).await?.0 {
                    Woke::Silent | Woke::NotYet => {
                        self.is_over();
                        return Some(self.last);
                    }
                    Woke::Off => return None,
                    Woke::Yes | Woke::No => {}
                },
            }
        }
    }

    /// Has the session woken for the mail that this node has told of, until the extension says what became of it, or
    /// often enough. `None` if it wakes no more.
    async fn tells(&mut self, seen: &Seen, agent: &AgentName, mut node: Client) -> Option<Next> {
        // Nothing is asked on this connection before `Heard`: with any question the mail counts as told.
        while self.unanswered < WAKES {
            if self.unanswered > 0 {
                match self.meanwhile(seen, &mut node).await? {
                    Meanwhile::Nothing => {}
                    Meanwhile::Listed => {
                        self.is_over();
                        return Some(Next::Asks);
                    }
                    Meanwhile::NodeGone => return Some(Next::Mail),
                }
            }
            let (woke, _asking) = self.wake(seen, agent).await?;
            if matches!(woke, Woke::Silent | Woke::NotYet) {
                continue;
            }
            // Without `Heard`, the node tells the one that comes next about this mail.
            let _ = node.ask(&Request::Heard).await;
            self.is_over();
            self.node = Some(node);
            return (woke != Woke::Off).then_some(Next::Mail);
        }
        if node.ask(&Request::Heard).await.is_err() {
            // The next node tells of it again, and then hears this.
            return Some(Next::Mail);
        }
        self.is_over();
        self.one_more = true;
        Some(Next::Asks)
    }

    /// Nothing is left of the mail that the session was woken for.
    fn is_over(&mut self) {
        self.unanswered = 0;
        self.one_more = false;
    }

    /// Until a minute after the last wake, or until that is not needed any more.
    async fn meanwhile(&mut self, seen: &Seen, node: &mut Client) -> Option<Meanwhile> {
        tokio::select! {
            biased;
            () = seen.unsure() => None,
            // The sender is in `seen`, so this does not fail.
            _ = self.listed.changed() => Some(Meanwhile::Listed),
            () = node.closed() => Some(Meanwhile::NodeGone),
            () = sleep_until(self.last + NOT_YET) => Some(Meanwhile::Nothing),
        }
    }

    /// Starts the extension once. With what is to be held until the node has heard of it: a server that ends waits for
    /// that, and one that ended in between would have the session woken twice. `None` if it was not started, or was cut
    /// off because the server ends.
    async fn wake<'a>(
        &mut self,
        seen: &'a Seen,
        agent: &AgentName,
    ) -> Option<(Woke, MutexGuard<'a, ()>)> {
        let asking = seen.asking.lock().await;
        let woke = seen.asks(agent, extension::wake).await?;
        self.last = Instant::now();
        // Only a call from after this is a later one.
        self.called.borrow_and_update();
        match woke {
            Woke::Silent | Woke::NotYet => self.unanswered += 1,
            Woke::Yes => self.knows = true,
            // The node tells about this mail no more, so only later mail tries again.
            Woke::No | Woke::Off => {}
        }
        Some((woke, asking))
    }

    /// The connection that told of it.
    async fn mail(&mut self) -> Client {
        loop {
            // Nothing but this keeps such a session in its mailbox after the node was started again.
            let mut node = match self.node.take() {
                Some(node) => node,
                None => watch(&self.session).await,
            };
            if self.hears(&mut node).await {
                return node;
            }
            sleep(AGAIN).await;
        }
    }

    /// `false` when this node is gone.
    async fn hears(&mut self, node: &mut Client) -> bool {
        loop {
            if self.knows {
                tokio::select! {
                    // The sender is in `seen`, so this does not fail.
                    _ = self.listed.changed() => self.knows = false,
                    () = node.closed() => return false,
                }
            }
            // What it gets now tells how things were before: only a mailbox from after it changes that.
            self.entered.borrow_and_update();
            match node.ask(&Request::WaitForMail).await {
                Ok(Reply::Unread(_)) => return true,
                // An older node. It is asked no more, but the one that comes after it is.
                Ok(Reply::Failed(why)) if why.starts_with(NOT_KNOWN) => {
                    node.closed().await;
                    return false;
                }
                // Another session has the mailbox, or this one has none for the node: until it has one again.
                Ok(Reply::Replaced | Reply::Failed(_))
                    if may_ask_again(node, &mut self.entered).await => {}
                Ok(_) | Err(_) => return false,
            }
        }
    }
}
