//! What the node has open to other machines. Nothing here makes the node wait: what takes time runs
//! beside it, and tells how it went as an `Event`.

use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use bark_link::{
    Ask, Code, Fetching, Giving, JoinError, Joined, Keeper, LinkError, LinkKey, LinkSecret, No,
    PairingPort, Partner, join,
};
use bark_proto::{Frame, MachineKey, MachineName, MessageId, SigningKey};
use bark_store::{INVITED, Paired};
use tokio::sync::{Mutex, OwnedMutexGuard, mpsc, oneshot, watch};
use tokio::task::JoinSet;
use tokio::time::{Instant, sleep_until, timeout};

use crate::line::{Heard, Line};
use crate::log::log;
use crate::{LinkState, PairingCode, Reply};

/// How long until it tries again to listen, for example on an address that this machine does not have
/// just now. Each further time doubles it.
const FIRST_WAIT: Duration = Duration::from_secs(1);
const LONGEST_WAIT: Duration = Duration::from_secs(30);

/// How long the other machines may take to hear that this node ends.
const GOODBYE: Duration = Duration::from_secs(1);

/// How long after a line about a stranger the next one may come, so that many do not fill the log.
const STRANGERS_QUIET: Duration = Duration::from_secs(60);

/// How long a message waits before it is offered again to a mailbox that was full.
pub const FULL_WAIT: Duration = Duration::from_secs(5);

pub struct Machines {
    secret: Arc<LinkSecret>,
    signs: Arc<SigningKey>,
    at: SocketAddr,
    /// Or why it is not open.
    link: Result<Keeper, String>,
    /// The address of the last one that the link ignored.
    strangers: Option<watch::Receiver<Option<IpAddr>>>,
    /// Until when nothing more is said about strangers.
    quiet_until: Option<Instant>,
    again_at: Instant,
    wait: Duration,
    /// Whose each link key is.
    paired: HashMap<LinkKey, MachineKey>,
    lines: HashMap<LinkKey, Line>,
    /// Why the last dial to each failed, until it connects.
    apart: HashMap<LinkKey, LinkError>,
    connections: u64,
    heard: (mpsc::Sender<Heard>, mpsc::Receiver<Heard>),
    /// Messages that a full mailbox refused, and when they may go again.
    full: Vec<(Instant, LinkKey, MessageId)>,
    invite: Option<Invite>,
    invites: u64,
    /// Only one pairing port can be open, and an old one takes a moment to close.
    port_is_free: Arc<Mutex<()>>,
    tasks: JoinSet<Option<Event>>,
}

struct Invite {
    /// Each one has its own.
    number: u64,
    /// The connection of whoever wanted it.
    by: u64,
    label: MachineName,
    /// `None` before it is open, and once the invite is over.
    port: Option<Port>,
    until: Instant,
    /// The machine that has used it, but has not said yet that it stored the pairing.
    joining: Option<Partner>,
    waits: Option<oneshot::Sender<Reply>>,
    /// What there is to say, but nobody waited for it yet.
    news: Option<Reply>,
}

struct Port {
    port: PairingPort,
    only: OwnedMutexGuard<()>,
}

/// Something that the node has to do.
pub enum Event {
    /// Open the link again.
    Again,
    /// There is a connection to these machines, and room on it.
    Ready(Vec<MachineKey>),
    Heard(MachineKey, Frame),
    /// The machine wants the files of a message.
    Gives(MachineKey, Box<Giving>),
    /// Store the invite and hand out its code.
    Opened {
        number: u64,
        port: Result<PairingPort, LinkError>,
        only: OwnedMutexGuard<()>,
        reply: oneshot::Sender<Reply>,
    },
    /// Somebody has a code.
    Asked(Ask),
    /// The other machine has stored the pairing too, or not.
    Answered {
        number: u64,
        is_confirmed: bool,
    },
    /// Nobody can use the invite any more.
    Over(&'static str),
    /// Store what the other machine has said.
    Joined {
        label: MachineName,
        joined: Result<Joined, JoinError>,
        /// Where it asked.
        at: SocketAddr,
        reply: oneshot::Sender<Reply>,
    },
}

/// Never ready without an address to listen on.
pub async fn next(machines: &mut Option<Machines>) -> Event {
    match machines {
        Some(machines) => machines.next().await,
        None => std::future::pending().await,
    }
}

impl Machines {
    pub async fn open(
        secret: LinkSecret,
        signs: Arc<SigningKey>,
        at: SocketAddr,
        paired: &[Paired],
    ) -> Self {
        let mut machines = Self {
            secret: Arc::new(secret),
            signs,
            at,
            link: Err(String::new()),
            strangers: None,
            quiet_until: None,
            again_at: Instant::now(),
            wait: FIRST_WAIT,
            paired: HashMap::new(),
            lines: HashMap::new(),
            apart: HashMap::new(),
            connections: 0,
            heard: mpsc::channel(4),
            full: Vec::new(),
            invite: None,
            invites: 0,
            port_is_free: Arc::default(),
            tasks: JoinSet::new(),
        };
        machines.listen(paired).await;
        machines
    }

    pub async fn listen(&mut self, paired: &[Paired]) {
        let peers: Vec<_> = paired
            .iter()
            .filter_map(|paired| {
                let link = LinkKey::from_bytes(&paired.partner.link).ok()?;
                Some((link, paired.partner.address, paired.partner.machine))
            })
            .collect();
        self.paired = peers
            .iter()
            .map(|(link, _, machine)| (*link, *machine))
            .collect();
        let peers = peers.into_iter().map(|(link, at, _)| (link, at));
        let link = Keeper::open(&self.secret, self.at, peers).await;
        let link = link.map_err(|error| error.to_string());
        if let Err(why) = &link
            && self.link.as_ref().err() != Some(why)
        {
            log(&format!("there is no link to other machines: {why}"));
        }
        self.again_at = Instant::now() + self.wait;
        self.wait = match link {
            Ok(_) => FIRST_WAIT,
            Err(_) => LONGEST_WAIT.min(2 * self.wait),
        };
        self.strangers = link.as_ref().ok().map(Keeper::stranger);
        self.apart.clear();
        self.link = link;
    }

    /// Nothing is lost when this is dropped before it ends.
    async fn next(&mut self) -> Event {
        loop {
            let is_open = self.link.is_ok();
            let again_at = self.again_at;
            let has_port = self.invite.as_ref().and_then(|it| it.port.as_ref());
            let until = has_port.and(self.invite.as_ref()).map(|it| it.until);
            let room_at = self.full.iter().map(|(at, ..)| *at).min();
            tokio::select! {
                event = connected(&mut self.link) => match event {
                    Some(bark_link::Event::Connected(connection)) => {
                        let peer = connection.peer();
                        let Some(machine) = self.paired.get(&peer).copied() else {
                            continue;
                        };
                        self.apart.remove(&peer);
                        self.connections += 1;
                        let heard = self.heard.0.clone();
                        let line = Line::open(connection, self.connections, machine, heard);
                        self.lines.insert(peer, line);
                        return Event::Ready(vec![machine]);
                    }
                    // It dials again by itself.
                    // Crossed dials and lost connections say only that there was one.
                    Some(bark_link::Event::Apart {
                        peer,
                        why: LinkError::Replaced | LinkError::Lost,
                    }) => drop(self.apart.remove(&peer)),
                    Some(bark_link::Event::Apart { peer, why }) => {
                        self.apart.insert(peer, why);
                    }
                    Some(bark_link::Event::Asked(giving)) => match self.paired.get(&giving.peer()) {
                        Some(machine) => return Event::Gives(*machine, Box::new(giving)),
                        // Its pairing has just ended.
                        None => drop(tokio::spawn(giving.no(No::NotForYou))),
                    },
                    None => {
                        self.lines.clear();
                        self.strangers = None;
                        self.link = Err("it has closed".into());
                        self.again_at = Instant::now() + self.wait;
                    }
                },
                ignored = ignored(&mut self.strangers) => match ignored {
                    Some(Some(ip)) => self.stranger(ip),
                    Some(None) => {}
                    None => self.strangers = None,
                },
                Some(Heard { peer, number, frame }) = self.heard.1.recv() => {
                    let Some(line) = self.lines.get(&peer).filter(|it| it.number == number) else {
                        continue;
                    };
                    match frame {
                        Ok(frame) => return Event::Heard(line.machine, frame),
                        Err(_) => drop(self.lines.remove(&peer)),
                    }
                }
                () = sleep_until(room_at.unwrap_or(again_at)), if room_at.is_some() => {
                    let ready = self.room();
                    if !ready.is_empty() {
                        return Event::Ready(ready);
                    }
                }
                () = sleep_until(again_at), if !is_open => {
                    self.again_at = Instant::now() + self.wait;
                    return Event::Again;
                }
                asked = asked(&mut self.invite) => return asked.map_or(
                    Event::Over("too many others connected to this machine. Invite again"),
                    Event::Asked,
                ),
                () = sleep_until(until.unwrap_or(again_at)), if until.is_some() => {
                    return Event::Over("nobody used the code in time. Invite again");
                }
                Some(ended) = self.tasks.join_next() => {
                    if let Ok(Some(event)) = ended {
                        return event;
                    }
                }
            }
        }
    }

    fn stranger(&mut self, ip: IpAddr) {
        let now = Instant::now();
        if self.quiet_until.is_some_and(|until| now < until) {
            return;
        }
        self.quiet_until = Some(now + STRANGERS_QUIET);
        log(&format!(
            "packets from {ip}, which is no paired machine, were ignored. If a paired machine has moved \
             there, pair it again (`bark invite`, `bark join`) to store its new address. More from \
             strangers are not logged for a minute"
        ));
    }

    pub fn state(&self, has_address: impl Fn(IpAddr) -> bool) -> LinkState {
        match (&self.link, self.closed(has_address)) {
            (_, Some(why)) => LinkState::Closed(why),
            (Ok(link), None) => LinkState::Open(link.address()),
            (Err(why), None) => LinkState::Closed(why.clone()),
        }
    }

    /// Why nothing can go over the link now. Its socket is never bound again, so it works again once
    /// the address is back.
    fn closed(&self, has_address: impl Fn(IpAddr) -> bool) -> Option<String> {
        match &self.link {
            Ok(link) if !has_address(link.address().ip()) => Some(format!(
                "this machine does not have {} any more, the address in `listen`. The link works \
                 again once it is back. If this machine has another address now, set `listen` to it \
                 and run `bark restart`",
                link.address().ip()
            )),
            Ok(_) => None,
            Err(why) => Some(why.clone()),
        }
    }

    pub fn is_connected(&self, link: &[u8; 32]) -> bool {
        let peer = LinkKey::from_bytes(link).ok();
        let link = self.link.as_ref().ok();
        link.zip(peer)
            .is_some_and(|(link, peer)| link.is_connected(&peer))
    }

    /// Why it is not connected, if a dial said so.
    pub fn why(&self, link: &[u8; 32]) -> Option<String> {
        let peer = LinkKey::from_bytes(link).ok()?;
        if self.is_connected(link) {
            return None;
        }
        Some(match self.apart.get(&peer)? {
            LinkError::OtherProtocol => {
                "it does not speak bark's protocol: it may run another version of bark".into()
            }
            why => why.to_string(),
        })
    }

    /// In place of the one that it had, if any.
    pub fn pair(&mut self, before: Option<[u8; 32]>, partner: &Partner) {
        if let Some(before) = before {
            self.part(&before);
        }
        self.paired.insert(partner.link, partner.machine);
        // It may be at another address now.
        self.apart.remove(&partner.link);
        if let Ok(link) = &self.link {
            link.pair(partner.link, partner.address);
        }
    }

    /// The invite that it used, if there still is one, ends too: the store does not know it any more.
    pub fn unpair(&mut self, link: &[u8; 32]) {
        self.part(link);
        let joining = self.invite.as_ref().and_then(|invite| invite.joining);
        if joining.is_some_and(|it| it.link.as_bytes() == link) {
            self.end_invite(|invite| {
                let why = format!(
                    "the pairing with {} was ended here. Invite again",
                    invite.label
                );
                Some(Reply::Rejected(why))
            });
        }
    }

    fn part(&mut self, link: &[u8; 32]) {
        let Ok(peer) = LinkKey::from_bytes(link) else {
            return;
        };
        self.lines.remove(&peer);
        self.paired.remove(&peer);
        self.apart.remove(&peer);
        if let Ok(link) = &self.link {
            link.unpair(&peer);
        }
    }

    /// The connection to that machine, if there is one.
    pub fn line(&mut self, machine: &MachineKey) -> Option<&mut Line> {
        self.lines
            .values_mut()
            .find(|line| line.machine == *machine)
    }

    /// The machines that there is a connection to.
    pub fn connected(&self) -> Vec<MachineKey> {
        self.lines.values().map(|line| line.machine).collect()
    }

    /// Since when there is a connection to it.
    pub fn since(&self, machine: &MachineKey) -> Option<Instant> {
        let line = self.lines.values().find(|line| line.machine == *machine);
        line.map(|line| line.since)
    }

    /// Closes the connection if the machine does not take what it is sent.
    pub fn send(&mut self, machine: &MachineKey, frame: Frame) {
        let Some((peer, line)) = self.lines.iter().find(|(_, line)| line.machine == *machine)
        else {
            return;
        };
        if !line.send(frame) {
            log(&format!(
                "machine {machine} takes too long to read, so its connection is closed"
            ));
            let peer = *peer;
            self.lines.remove(&peer);
        }
    }

    /// Closes the connection to that machine. The link dials again by itself.
    pub fn hang_up(&mut self, machine: &MachineKey) {
        self.lines.retain(|_, line| line.machine != *machine);
    }

    /// Closes all connections, which may be dead, and dials again at once.
    pub fn start_over(&mut self) {
        self.apart.clear();
        if let Ok(link) = &self.link {
            link.start_over();
        }
    }

    /// Dials the machine now if there is no connection.
    pub fn nudge(&self, machine: &MachineKey) {
        let peer = self.paired.iter().find(|(_, it)| *it == machine);
        if let (Ok(link), Some((peer, _))) = (&self.link, peer) {
            link.nudge(*peer);
        }
    }

    /// Dials for the files of a message, once somebody waits for it. None without a link.
    pub fn fetch(
        &self,
        machine: &MachineKey,
        id: MessageId,
    ) -> Option<impl Future<Output = Result<Fetching, LinkError>> + Send + 'static> {
        let (peer, _) = self.lines.iter().find(|(_, it)| it.machine == *machine)?;
        self.link.as_ref().ok().map(|link| link.fetch(*peer, id))
    }

    /// A full mailbox refused the message, so it waits a while before it is offered again.
    pub fn later(&mut self, machine: &MachineKey, id: MessageId) {
        let line = self
            .lines
            .iter_mut()
            .find(|(_, line)| line.machine == *machine);
        if let Some((peer, line)) = line
            && line.messages.remove(&id)
        {
            line.full.insert(id);
            self.full.push((Instant::now() + FULL_WAIT, *peer, id));
        }
    }

    /// Lets the messages whose time has come go again, and says to which machines.
    fn room(&mut self) -> Vec<MachineKey> {
        let now = Instant::now();
        let (due, waits) = self.full.drain(..).partition(|(at, ..)| *at <= now);
        self.full = waits;
        let mut ready = Vec::new();
        for (_, peer, id) in due {
            if let Some(line) = self.lines.get_mut(&peer)
                && line.full.remove(&id)
                && !ready.contains(&line.machine)
            {
                ready.push(line.machine);
            }
        }
        ready
    }

    /// Opens the port for it, in place of the one of the invite before.
    pub fn invite(
        &mut self,
        by: u64,
        label: MachineName,
        has_address: impl Fn(IpAddr) -> bool,
        reply: oneshot::Sender<Reply>,
    ) {
        if let Some(why) = self.closed(has_address) {
            let why = format!("there is no link to other machines: {why}");
            let _ = reply.send(Reply::Rejected(why));
            return;
        }
        self.over("there is a newer invite");
        self.invites += 1;
        let number = self.invites;
        self.invite = Some(Invite {
            number,
            by,
            label,
            port: None,
            until: Instant::now(),
            joining: None,
            waits: None,
            news: None,
        });
        // The configuration has made sure that there is a next one.
        let at = SocketAddr::new(self.at.ip(), self.at.port() + 1);
        let (secret, is_free) = (Arc::clone(&self.secret), Arc::clone(&self.port_is_free));
        self.tasks.spawn(async move {
            let only = is_free.lock_owned().await;
            let port = PairingPort::open(&secret, at).await;
            Some(Event::Opened {
                number,
                port,
                only,
                reply,
            })
        });
    }

    /// Whom the port that has been opened is for, if anybody still wants it.
    pub fn is_for(&self, number: u64) -> Option<&MachineName> {
        let invite = self.invite.as_ref().filter(|it| it.number == number);
        invite.map(|invite| &invite.label)
    }

    /// The invite is stored, so its code may be used from now on.
    pub fn invited(&mut self, port: PairingPort, only: OwnedMutexGuard<()>) -> PairingCode {
        let code = PairingCode::new(port.code().to_string());
        if let Some(invite) = &mut self.invite {
            invite.port = Some(Port { port, only });
            invite.until = Instant::now() + INVITED;
        }
        code
    }

    pub fn close(&mut self, port: PairingPort, only: OwnedMutexGuard<()>) {
        self.tasks.spawn(async move {
            port.close().await;
            drop(only);
            None
        });
    }

    /// Whoever invited a machine waits for it.
    pub fn await_joining(&mut self, by: u64, reply: oneshot::Sender<Reply>) {
        let Some(invite) = self.invite.as_mut().filter(|invite| invite.by == by) else {
            let _ = reply.send(Reply::Rejected("there is no invite any more".into()));
            return;
        };
        let Some(news) = invite.news.take() else {
            invite.waits = Some(reply);
            return;
        };
        let _ = reply.send(news);
        if invite.port.is_none() {
            self.invite = None;
        }
    }

    /// Says something to whoever invited, but the invite goes on.
    pub fn hint(&mut self, what: String) {
        if let Some(invite) = &mut self.invite {
            invite.say(Reply::NotYet(what));
        }
    }

    /// The pairing is stored, and the other machine may hear it.
    pub fn accept(&mut self, ask: Ask) {
        let Some(invite) = &mut self.invite else {
            return ask.refuse();
        };
        invite.joining = Some(ask.partner());
        let Ok(link) = &self.link else {
            return ask.refuse();
        };
        let (number, signs, at) = (invite.number, Arc::clone(&self.signs), link.address());
        self.tasks.spawn(async move {
            let is_confirmed = ask.accept(&signs, at).await;
            Some(Event::Answered {
                number,
                is_confirmed,
            })
        });
    }

    /// Whether that was the end of the invite.
    pub fn answered(&mut self, number: u64, is_confirmed: bool) -> bool {
        let open = self.invite.as_ref().filter(|it| it.port.is_some());
        let Some(invite) = open.filter(|it| it.number == number) else {
            return false;
        };
        let label = &invite.label;
        if is_confirmed {
            self.end_invite(|invite| invite.paired(true));
        } else {
            let what = format!(
                "{label} is paired here, but did not say that it stored that too. The same `bark join` \
                 works again there, and `bark unpair {label}` ends it here"
            );
            self.hint(what);
        }
        is_confirmed
    }

    pub fn over(&mut self, why: &str) {
        self.end_invite(|invite| {
            let paired = invite.paired(false);
            paired.or_else(|| Some(Reply::Rejected(why.into())))
        });
    }

    /// Whether whoever invited is gone, and with them the invite.
    pub fn is_taken_back(&mut self, by: u64) -> bool {
        let is_its = self.invite.as_ref().is_some_and(|it| it.by == by);
        if is_its {
            self.end_invite(|_| None);
        }
        is_its
    }

    /// Closes the port. The last word waits if nobody asked for it yet.
    fn end_invite(&mut self, last: impl FnOnce(&Invite) -> Option<Reply>) {
        let Some(mut invite) = self.invite.take() else {
            return;
        };
        if let Some(Port { port, only }) = invite.port.take() {
            self.close(port, only);
        }
        if let Some(last) = last(&invite) {
            invite.say(last);
            self.invite = invite.news.is_some().then_some(invite);
        }
    }

    pub fn join(&mut self, code: Code, label: MachineName, reply: oneshot::Sender<Reply>) {
        let at = match &self.link {
            Ok(link) => link.address(),
            Err(why) => {
                let why = format!("there is no link to other machines: {why}");
                let _ = reply.send(Reply::Rejected(why));
                return;
            }
        };
        let (secret, signs) = (Arc::clone(&self.secret), Arc::clone(&self.signs));
        self.tasks.spawn(async move {
            let joined = join(&secret, &signs, at, &code).await;
            Some(Event::Joined {
                label,
                joined,
                at: code.address(),
                reply,
            })
        });
    }

    /// Tells the other machine that the pairing is stored here too.
    pub fn confirm(&mut self, joined: Joined) {
        self.tasks.spawn(async move {
            joined.confirm().await;
            None
        });
    }

    /// Tells the other machines that this node ends.
    pub async fn end(self) {
        let link = async {
            if let Ok(link) = self.link {
                link.close().await;
            }
        };
        let port = async {
            if let Some(Port { port, .. }) = self.invite.and_then(|invite| invite.port) {
                port.close().await;
            }
        };
        let _ = timeout(GOODBYE, async { tokio::join!(link, port) }).await;
    }
}

impl Invite {
    /// Only the last word is kept, for when nobody waits just now.
    fn say(&mut self, what: Reply) {
        match self.waits.take() {
            Some(waits) => drop(waits.send(what)),
            None => self.news = Some(what),
        }
    }

    fn paired(&self, is_confirmed: bool) -> Option<Reply> {
        self.joining.map(|its| Reply::Paired {
            label: self.label.clone(),
            key: its.machine,
            is_confirmed,
        })
    }
}

/// `None` once the link is gone.
async fn ignored(
    strangers: &mut Option<watch::Receiver<Option<IpAddr>>>,
) -> Option<Option<IpAddr>> {
    let Some(strangers) = strangers else {
        return std::future::pending().await;
    };
    strangers.changed().await.ok()?;
    Some(*strangers.borrow_and_update())
}

async fn connected(link: &mut Result<Keeper, String>) -> Option<bark_link::Event> {
    match link {
        Ok(link) => link.next().await,
        Err(_) => std::future::pending().await,
    }
}

async fn asked(invite: &mut Option<Invite>) -> Option<Ask> {
    match invite.as_mut().and_then(|invite| invite.port.as_mut()) {
        Some(Port { port, .. }) => port.next().await,
        None => std::future::pending().await,
    }
}
