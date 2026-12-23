use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Instant;

use iroh::endpoint::{self, WeakConnectionHandle};
use tokio::sync::{Notify, watch};
use tokio::task::{AbortHandle, JoinSet};
use tokio::time::sleep_until;

use crate::connection::{REPLACED, meaning};
use crate::{Connection, Link, LinkError, LinkKey, LinkSecret, Upkeep};

/// Keeps one connection to each paired machine. It dials again by itself when one ends, as [`Upkeep`]
/// says. Works only while somebody waits in [`Keeper::next`].
#[derive(Debug)]
pub struct Keeper {
    link: Link,
    lines: Lines,
    dials: JoinSet<Option<Event>>,
}

/// What `next` has to tell.
#[derive(Debug)]
#[expect(clippy::large_enum_variant, reason = "there is one at a time")]
pub enum Event {
    /// It takes the place of any older connection with this machine, which has been closed.
    Connected(Connection),
    /// A dial failed, and there is no connection. It dials again by itself.
    Apart { peer: LinkKey, why: LinkError },
}

impl Keeper {
    /// See [`Link::open`].
    pub async fn open(
        secret: &LinkSecret,
        at: SocketAddr,
        paired: impl IntoIterator<Item = (LinkKey, SocketAddr)>,
    ) -> Result<Self, LinkError> {
        let paired: Vec<_> = paired.into_iter().collect();
        let lines = Lines::new(secret.key());
        for (peer, at) in &paired {
            lines.pair(*peer, *at);
        }
        let its = lines.clone();
        let stays = move |peer, connection: &_| its.arrives(peer, connection);
        Ok(Self {
            link: Link::open_with(secret, at, paired, stays).await?,
            lines,
            dials: JoinSet::new(),
        })
    }

    pub fn key(&self) -> LinkKey {
        self.link.key()
    }

    /// See [`Link::address`].
    pub fn address(&self) -> SocketAddr {
        self.link.address()
    }

    /// See [`Link::stranger`].
    pub fn stranger(&self) -> watch::Receiver<Option<IpAddr>> {
        self.link.stranger()
    }

    /// See [`Link::pair`]. Dials at once if there is no connection, or if the address is a new one.
    pub fn pair(&self, peer: LinkKey, at: SocketAddr) {
        self.link.pair(peer, at);
        self.lines.pair(peer, at);
        self.nudge(peer);
    }

    /// See [`Link::unpair`].
    pub fn unpair(&self, peer: &LinkKey) {
        self.lines.lock().remove(peer);
        self.link.unpair(peer);
    }

    pub fn is_connected(&self, peer: &LinkKey) -> bool {
        let lines = self.lines.lock();
        lines.get(peer).is_some_and(|line| line.kept.is_some())
    }

    /// Dials now if there is no connection, for example because there is a new message.
    pub fn nudge(&self, peer: LinkKey) {
        if let Some(line) = self.lines.lock().get_mut(&peer) {
            line.upkeep.nudge(Instant::now());
        }
        self.lines.changed.notify_one();
    }

    /// Closes all connections and dials again. After this machine slept, they may be dead without
    /// anybody knowing.
    pub fn start_over(&self) {
        for line in self.lines.lock().values_mut() {
            line.start_over();
        }
        self.lines.changed.notify_one();
    }

    /// `None` once the link has closed. Nothing is lost when this is dropped before it ends.
    pub async fn next(&mut self) -> Option<Event> {
        loop {
            let due = self.dial();
            let dial_again = async {
                match due {
                    Some(due) => sleep_until(due.into()).await,
                    None => std::future::pending().await,
                }
            };
            tokio::select! {
                arrived = self.link.accept() => {
                    let event = Event::Connected(arrived?);
                    if self.lines.is_still_so(&event) {
                        return Some(event);
                    }
                }
                Some(ended) = self.dials.join_next() => {
                    if let Ok(Some(event)) = ended
                        && self.lines.is_still_so(&event)
                    {
                        return Some(event);
                    }
                }
                () = self.lines.changed.notified() => {}
                () = dial_again => {}
            }
        }
    }

    /// See [`Link::close`].
    pub async fn close(self) {
        self.link.close().await;
    }

    /// Dials every machine whose time has come, and says when the next one's comes.
    fn dial(&mut self) -> Option<Instant> {
        let now = Instant::now();
        let mut next: Option<Instant> = None;
        for (peer, line) in self.lines.lock().iter_mut() {
            let Some(due) = line.upkeep.dial_at() else {
                continue;
            };
            if due > now {
                next = Some(next.map_or(due, |next| next.min(due)));
                continue;
            }
            line.upkeep.dials();
            let number = self.lines.number();
            let (dialler, lines, peer) = (self.link.dialler(), self.lines.clone(), *peer);
            // It is judged as soon as it ends, not when somebody asks. By then another connection may
            // have come that did not cross it, but follows it.
            let task = self.dials.spawn(async move {
                let dialled = dialler.connect(peer).await;
                lines.dialled(peer, number, dialled)
            });
            line.dial = Some((number, task));
        }
        next
    }
}

/// How it stands with each paired machine.
#[derive(Debug, Clone)]
struct Lines {
    own: LinkKey,
    lines: Arc<Mutex<HashMap<LinkKey, Line>>>,
    /// Something may have to be dialled sooner.
    changed: Arc<Notify>,
    /// The last number that a dial or a connection got. Each gets its own, so that what an old one says
    /// is never taken for the one of now.
    count: Arc<AtomicU64>,
}

#[derive(Debug)]
struct Line {
    upkeep: Upkeep,
    at: SocketAddr,
    /// The dial that is under way.
    dial: Option<(u64, AbortHandle)>,
    kept: Option<(u64, WeakConnectionHandle)>,
}

impl Lines {
    fn new(own: LinkKey) -> Self {
        Self {
            own,
            lines: Arc::default(),
            changed: Arc::default(),
            count: Arc::default(),
        }
    }

    fn number(&self) -> u64 {
        self.count.fetch_add(1, Ordering::Relaxed)
    }

    fn lock(&self) -> MutexGuard<'_, HashMap<LinkKey, Line>> {
        self.lines.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn pair(&self, peer: LinkKey, at: SocketAddr) {
        let mut lines = self.lock();
        let line = lines.entry(peer).or_insert_with(|| Line {
            upkeep: Upkeep::new(self.own, peer, Instant::now()),
            at,
            dial: None,
            kept: None,
        });
        if std::mem::replace(&mut line.at, at) != at {
            line.start_over();
        }
    }

    fn arrives(&self, peer: LinkKey, connection: &endpoint::Connection) -> bool {
        let mut lines = self.lock();
        let Some(line) = lines.get_mut(&peer) else {
            return false;
        };
        let stays = line.upkeep.arrives(Instant::now());
        if stays {
            self.keep(line, peer, connection);
        }
        stays
    }

    /// Closes the connection, by dropping it, if it does not stay.
    fn dialled(
        &self,
        peer: LinkKey,
        number: u64,
        dialled: Result<Connection, LinkError>,
    ) -> Option<Event> {
        let mut lines = self.lock();
        let line = lines.get_mut(&peer)?;
        line.dial.take_if(|dial| dial.0 == number)?;
        match dialled {
            Ok(connection) => line.upkeep.dialled(Instant::now()).then(|| {
                self.keep(line, peer, connection.inner());
                Event::Connected(connection)
            }),
            Err(why) => {
                line.upkeep.failed(Instant::now(), &why, chance());
                (line.kept.is_none()).then_some(Event::Apart { peer, why })
            }
        }
    }

    /// In place of the one before.
    fn keep(&self, line: &mut Line, peer: LinkKey, connection: &endpoint::Connection) {
        line.close(REPLACED);
        let (number, handle) = (self.number(), connection.weak_handle());
        let ended = handle.closed();
        line.kept = Some((number, handle));
        let lines = self.clone();
        tokio::spawn(async move {
            let why = ended.await.map(|end| meaning(&end.reason));
            if let Some(line) = lines.lock().get_mut(&peer)
                && line.kept.as_ref().is_some_and(|kept| kept.0 == number)
            {
                line.ended(&why.unwrap_or(LinkError::Lost));
                lines.changed.notify_one();
            }
        });
    }

    /// Something else may have happened while it waited for somebody to ask.
    fn is_still_so(&self, event: &Event) -> bool {
        let lines = self.lock();
        let kept = |peer| lines.get(peer).map(|line| line.kept.as_ref());
        match event {
            Event::Connected(connection) => {
                let kept = kept(&connection.peer()).flatten();
                let kept = kept.and_then(|(_, kept)| kept.upgrade());
                kept.is_some_and(|kept| kept.stable_id() == connection.inner().stable_id())
            }
            Event::Apart { peer, .. } => kept(peer).is_some_and(|kept| kept.is_none()),
        }
    }
}

impl Line {
    fn ended(&mut self, why: &LinkError) {
        self.kept = None;
        self.upkeep.ended(Instant::now(), why, chance());
    }

    fn start_over(&mut self) {
        self.close(0);
        // The other machine would take it for a newer one if it still got through.
        if let Some((_, task)) = self.dial.take() {
            task.abort();
        }
        self.upkeep.start_over(Instant::now());
    }

    fn close(&mut self, why: u32) {
        if let Some(kept) = self.kept.take().and_then(|(_, kept)| kept.upgrade()) {
            kept.close(why.into(), b"");
        }
    }
}

/// From 0 to 1. Without random numbers there is no key either, so this never fails later on.
fn chance() -> f64 {
    getrandom::u32().map_or(0.5, |number| f64::from(number) / f64::from(u32::MAX))
}
