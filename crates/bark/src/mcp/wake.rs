//! Wakes a session whose agent program has no hook that waits for mail. The server asks the node, on a second
//! connection, to say when mail has come that the session was not told about. Then the extension of the agent
//! program wakes the session: only that knows how. Whether it does, the extension says once, before anything
//! waits.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex as Lock, PoisonError};
use std::time::Duration;

use bark_node::{AgentName, NOT_KNOWN, Reply, Request};
use serde_json::{Map, Value};
use tokio::sync::Mutex;
use tokio::sync::watch::{Receiver, Sender};
use tokio::time::{sleep, timeout};

use super::{AGAIN, PAUSE, Said, Session, watch};
use crate::agents;
use crate::extension::{self, Woke};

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
    thread: Lock<Thread>,
    /// Each time that the session has listed its inbox.
    listed: Sender<()>,
    /// Each time that the session has got a mailbox, again or another one.
    entered: Sender<()>,
    /// The server ends: what the extension is doing for it ends too.
    ending: Arc<AtomicBool>,
    /// Held while the extension is asked.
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
        let mut thread = self.thread.lock().unwrap_or_else(PoisonError::into_inner);
        *thread = match (&*thread, named) {
            (Thread::NoCall, Some(named)) => Thread::One(named.to_owned()),
            (Thread::One(one), Some(named)) if one == named => return,
            _ => Thread::Unsure,
        };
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
        let _ = timeout(Duration::from_secs(1), self.asking.lock()).await;
    }

    /// After a tool call, and only the first time: before it, the session has no mailbox, and an agent
    /// program that names the conversation has not named it.
    pub fn start(self: &Arc<Self>, session: &Arc<Mutex<Session>>, agent: &Said) {
        let Some(agent) = agent.get().cloned().flatten() else {
            return;
        };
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
        match &*self.thread.lock().unwrap_or_else(PoisonError::into_inner) {
            Thread::One(one) => Ok(Some(one.clone())),
            Thread::NoCall | Thread::Unsure => Err(()),
        }
    }

    /// Asks the extension, off the thread that serves the tools: it may take seconds.
    async fn asks(&self, agent: &AgentName, question: Question) -> Woke {
        let Ok(thread) = self.thread(agent) else {
            return Woke::Off;
        };
        let _asking = self.asking.lock().await;
        // After this, the server waits for nothing that is started here.
        if self.ending.load(Ordering::Relaxed) {
            return Woke::No;
        }
        let (agent, ending) = (agent.as_str().to_owned(), Arc::clone(&self.ending));
        let asked = tokio::task::spawn_blocking(move || {
            let goes_on = || !ending.load(Ordering::Relaxed);
            question(&agent, thread.as_deref(), &goes_on)
        });
        asked.await.unwrap_or(Woke::No)
    }
}

/// For as long as the server runs, unless the extension does not wake, or says that waking is turned off.
///
/// A session that was woken is not woken again before it has listed its inbox: until then it knows that
/// there is mail, and what comes meanwhile is in the same list.
async fn wait(seen: Arc<Seen>, session: Arc<Mutex<Session>>, agent: AgentName) {
    if seen.asks(&agent, extension::would_wake).await != Woke::Yes {
        return;
    }
    let (mut listed, mut entered) = (seen.listed.subscribe(), seen.enters());
    loop {
        // Nothing but this keeps such a session in its mailbox after the node was started again.
        let mut node = watch(&session).await;
        loop {
            // What it gets now tells how things were before: only a mailbox from after it changes that.
            entered.borrow_and_update();
            match node.ask(&Request::WaitForMail).await {
                Ok(Reply::Unread(_)) => {
                    listed.borrow_and_update();
                    match seen.asks(&agent, extension::wake).await {
                        // Until it has listed. The sender of this is in `seen`, so it does not fail.
                        Woke::Yes => drop(listed.changed().await),
                        // Not woken: the node tells about this mail no more, so only later mail tries again.
                        Woke::No => {}
                        Woke::Off => return,
                    }
                }
                // An older node. It is asked no more, but the one that comes after it is.
                Ok(Reply::Failed(why)) if why.starts_with(NOT_KNOWN) => {
                    node.closed().await;
                    break;
                }
                // Another session has the mailbox, or this one has none for the node: until it has one again.
                Ok(Reply::Replaced | Reply::Failed(_)) => tokio::select! {
                    _ = entered.changed() => {}
                    () = sleep(PAUSE) => {}
                    () = node.closed() => break,
                },
                Ok(_) | Err(_) => break,
            }
        }
        sleep(AGAIN).await;
    }
}

/// Whether it has the form of a UUID: 32 hexadecimal digits in five groups.
fn is_uuid(text: &str) -> bool {
    let groups: Vec<_> = text.split('-').collect();
    let lengths = groups.iter().map(|group| group.len());
    lengths.eq([8, 4, 4, 4, 12])
        && groups
            .iter()
            .all(|group| group.bytes().all(|it| it.is_ascii_hexdigit()))
}
