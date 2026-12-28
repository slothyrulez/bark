use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Instant;

use bark_proto::MessageId;
use iroh::endpoint::{self, WeakConnectionHandle};
use tokio::sync::{Notify, watch};
use tokio::task::{AbortHandle, JoinSet};
use tokio::time::sleep_until;

use crate::connection::{REPLACED, meaning};
use crate::files::Streams;
use crate::link::Arrived;
use crate::{Connection, Fetching, Giving, Link, LinkError, LinkKey, LinkSecret, Turns, Upkeep};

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
    /// A machine wants the files of a message. It takes the place of any older one of this machine.
    Asked(Giving),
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
        let its = lines.clone();
        let gives = move |peer, connection: &_| its.asks(peer, connection);
        Ok(Self {
            link: Link::open_with(secret, at, paired, stays, gives).await?,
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
        self.lines.turned.notify_waiters();
    }

    /// Fetches the files of a message over a connection of their own. Waits for its turn, as [`Turns`]
    /// says, and after a failure as long as that says. Fails at once if there is no link to that
    /// machine, and as soon as it ends. It needs nobody in [`Keeper::next`].
    pub fn fetch(
        &self,
        peer: LinkKey,
        message: MessageId,
    ) -> impl Future<Output = Result<Fetching, LinkError>> + Send + use<> {
        let (dialler, lines) = (self.link.dialler(), self.lines.clone());
        async move {
            loop {
                let dial = lines.turn(peer).await?;
                let dialled = tokio::select! {
                    dialled = dialler.files(peer, message) => dialled,
                    () = dial.is_off() => return Err(LinkError::Lost),
                };
                match dial.ended(dialled) {
                    Ok(Some(fetching)) => return Ok(fetching),
                    Ok(None) | Err(LinkError::Busy) => {}
                    Err(why) => return Err(why),
                }
            }
        }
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
        self.lines.turned.notify_waiters();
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
                arrived = self.link.accept_any() => {
                    let event = match arrived? {
                        Arrived::Link(connection) => Event::Connected(connection),
                        Arrived::Files(giving) => Event::Asked(giving),
                    };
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
    /// Something else may be so for those that wait to fetch files.
    turned: Arc<Notify>,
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
    files: Files,
}

/// The connection for files with a machine. It is there only while the link is.
#[derive(Debug)]
struct Files {
    turns: Turns,
    /// The dial that is under way.
    dial: Option<u64>,
    kept: Option<(u64, WeakConnectionHandle)>,
}

impl Lines {
    fn new(own: LinkKey) -> Self {
        Self {
            own,
            lines: Arc::default(),
            changed: Arc::default(),
            turned: Arc::default(),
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
            files: Files {
                turns: Turns::new(self.own, peer, Instant::now()),
                dial: None,
                kept: None,
            },
        });
        if std::mem::replace(&mut line.at, at) != at {
            line.start_over();
            self.turned.notify_waiters();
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
                lines.turned.notify_waiters();
            }
        });
    }

    /// Waits until this machine may dial for files, and does so from then on.
    async fn turn(&self, peer: LinkKey) -> Result<Dial, LinkError> {
        loop {
            let turned = self.turned.notified();
            tokio::pin!(turned);
            // From here on nothing is missed.
            turned.as_mut().enable();
            let due = {
                let mut lines = self.lock();
                let line = lines.get_mut(&peer).ok_or(LinkError::NotPaired)?;
                if line.kept.is_none() {
                    return Err(LinkError::Lost);
                }
                let due = line.files.turns.dial_at();
                if due.is_some_and(|due| due <= Instant::now()) {
                    line.files.turns.dials();
                    let number = self.number();
                    line.files.dial = Some(number);
                    let lines = self.clone();
                    return Ok(Dial(Turn {
                        lines,
                        peer,
                        number,
                    }));
                }
                due
            };
            let its_time = async {
                match due {
                    Some(due) => sleep_until(due.into()).await,
                    None => std::future::pending().await,
                }
            };
            tokio::select! {
                () = turned => {}
                () = its_time => {}
            }
        }
    }

    /// Another machine wants to fetch files. `None` if not now.
    fn asks(&self, peer: LinkKey, connection: &endpoint::Connection) -> Option<Turn> {
        let mut lines = self.lock();
        let line = lines.get_mut(&peer)?;
        let may_fetch = line.kept.is_some() && line.files.turns.arrives();
        may_fetch.then(|| self.keep_files(&mut line.files, peer, self.number(), connection))
    }

    /// In place of the one before.
    fn keep_files(
        &self,
        files: &mut Files,
        peer: LinkKey,
        number: u64,
        connection: &endpoint::Connection,
    ) -> Turn {
        files.close(REPLACED);
        let handle = connection.weak_handle();
        let ended = handle.closed();
        files.kept = Some((number, handle));
        let lines = self.clone();
        let turn = Turn {
            lines,
            peer,
            number,
        };
        let its = turn.clone();
        tokio::spawn(async move {
            ended.await;
            its.ended(Some(&LinkError::Lost));
        });
        turn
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
            Event::Asked(giving) => {
                let line = lines.get(&giving.peer());
                line.is_some_and(|line| line.files.runs(giving.number()))
            }
        }
    }
}

/// The transfer with this number, or the dial that may become one. What is said of it counts only as
/// long as it is the one of now.
#[derive(Debug, Clone)]
pub(crate) struct Turn {
    lines: Lines,
    peer: LinkKey,
    number: u64,
}

impl Turn {
    pub(crate) fn peer(&self) -> LinkKey {
        self.peer
    }

    pub(crate) fn number(&self) -> u64 {
        self.number
    }

    pub(crate) fn asked(&self) {
        self.tell(|files| {
            if files.runs(self.number) {
                files.turns.asked();
            }
        });
    }

    pub(crate) fn done(&self) {
        self.ended(None);
    }

    fn ended(&self, why: Option<&LinkError>) {
        self.tell(|files| {
            if files.runs(self.number) {
                files.kept = None;
                files.turns.ended(Instant::now(), why, chance());
            }
        });
    }

    fn tell<T>(&self, what: impl FnOnce(&mut Files) -> T) -> Option<T> {
        let mut lines = self.lines.lock();
        let told = lines.get_mut(&self.peer);
        let told = told.map(|line| what(&mut line.files));
        drop(lines);
        self.lines.turned.notify_waiters();
        told
    }
}

/// A dial for files that is under way. It is given up if this is dropped.
#[derive(Debug)]
struct Dial(Turn);

impl Dial {
    /// Ends when the link does, or whatever else makes this dial an old one.
    async fn is_off(&self) {
        let Turn {
            lines,
            peer,
            number,
        } = &self.0;
        loop {
            let turned = lines.turned.notified();
            tokio::pin!(turned);
            turned.as_mut().enable();
            let dial = lines.lock().get(peer).and_then(|line| line.files.dial);
            if dial != Some(*number) {
                return;
            }
            turned.await;
        }
    }

    /// `None` if a dial of the other machine that crossed it stays. Then the connection is closed, by
    /// dropping it.
    fn ended(self, dialled: Result<Streams, LinkError>) -> Result<Option<Fetching>, LinkError> {
        let streams = dialled.inspect_err(|why| self.ends(Some(why)))?;
        let Turn {
            lines,
            peer,
            number,
        } = &self.0;
        let ended = self.0.tell(|files| {
            files.dial.take_if(|dial| dial == number)?;
            let stays = files.turns.dialled();
            Some(stays.then(|| lines.keep_files(files, *peer, *number, streams.inner())))
        });
        let turn = ended.flatten().ok_or(LinkError::Lost)?;
        Ok(turn.map(|turn| Fetching::new(streams, turn)))
    }

    /// `why` it failed. `None` if nobody waits for it any more.
    fn ends(&self, why: Option<&LinkError>) {
        self.0.tell(|files| {
            if files.dial.take_if(|dial| *dial == self.0.number).is_none() {
                return;
            }
            match why {
                Some(why) => files.turns.failed(Instant::now(), why, chance()),
                None => files.turns.gives_up(Instant::now()),
            }
        });
    }
}

impl Drop for Dial {
    fn drop(&mut self) {
        self.ends(None);
    }
}

impl Files {
    fn runs(&self, number: u64) -> bool {
        self.kept.as_ref().is_some_and(|kept| kept.0 == number)
    }

    fn close(&mut self, why: u32) {
        if let Some(kept) = self.kept.take().and_then(|(_, kept)| kept.upgrade()) {
            kept.close(why.into(), b"");
        }
    }

    fn start_over(&mut self) {
        self.close(0);
        self.dial = None;
        self.turns.start_over(Instant::now());
    }
}

impl Line {
    fn ended(&mut self, why: &LinkError) {
        self.kept = None;
        self.files.start_over();
        self.upkeep.ended(Instant::now(), why, chance());
    }

    fn start_over(&mut self) {
        self.close(0);
        self.files.start_over();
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
