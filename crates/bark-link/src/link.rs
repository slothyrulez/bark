use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use bark_proto::{ALPN, FrameError, MessageId};
use iroh::endpoint::{
    self, AfterHandshakeOutcome, ConnectError, ConnectOptions, ConnectingError, EndpointHooks,
    Incoming, IncomingAddr, QuicTransportConfig, WeakConnectionHandle, presets,
};
use iroh::{Endpoint, EndpointAddr, RelayMode, TransportAddr};
use rustls::NamedGroup;
use tokio::sync::{mpsc, watch};
use tokio::task::{self, JoinSet};
use tokio::time::timeout;

use crate::connection::{BUSY, NOT_PAIRED, REPLACED, meaning};
use crate::files::{FILES, FILES_ROOM, Giving, Streams};
use crate::keeper::Turn;
use crate::transport::{Senders, Transport, from_iroh, to_iroh};
use crate::{Connection, LinkKey, LinkSecret};

/// How long a machine may say nothing before its connection ends. While it lives, it says something
/// every 5 seconds. It can take 5 seconds more, because what this side sends starts the time again.
const SILENCE: Duration = Duration::from_secs(15);

/// How long a new connection may take until both sides know each other.
pub(crate) const PATIENCE: Duration = Duration::from_secs(10);

/// How much of what a machine sent may wait here. It hears that there is room again after each eighth.
/// The other side makes new room in steps of an eighth of it, so above 256 KiB a slow line needs more
/// time than `STUCK` allows for each `PIECE`.
const ROOM: u32 = 262_144;

/// How many may be on their way in at once. Anybody at the address of a paired machine can start one.
const ARRIVING: usize = 32;

/// How many of them may come from one address, so that one machine cannot take every place.
const ARRIVING_FROM_ONE: usize = 4;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum LinkError {
    #[error("cannot listen on {at}: {why}")]
    Open { at: SocketAddr, why: String },
    #[error("this machine is not paired with it")]
    NotPaired,
    #[error("it is not paired with this machine")]
    Refused,
    #[error("there is no answer")]
    Silent,
    #[error("it takes no more messages")]
    Stuck,
    #[error("there is no connection")]
    Lost,
    #[error("a newer connection took its place")]
    Replaced,
    #[error("it is not this machine's turn to fetch files")]
    Busy,
    #[error("a piece of a file is never that large")]
    TooLarge,
    #[error("another machine is at that address")]
    OtherMachine,
    #[error("it does not speak bark's protocol")]
    OtherProtocol,
    #[error(transparent)]
    Frame(#[from] FrameError),
}

/// This machine's end of the link. It knows only the machines it is paired with: nobody else gets
/// past the handshake, and every key exchange is safe against quantum computers.
#[derive(Debug)]
pub struct Link {
    dialler: Dialler,
    address: SocketAddr,
    key: LinkKey,
    arrived: mpsc::Receiver<Connection>,
    asked: mpsc::Receiver<Giving>,
    stranger: watch::Sender<Option<IpAddr>>,
    /// Ends when this is dropped.
    _arriving: JoinSet<()>,
}

impl Link {
    /// Listens on `at`, and on nothing else. It has to be one address, because answers come from there.
    /// Each paired machine comes with its address: whatever comes from others is ignored.
    pub async fn open(
        secret: &LinkSecret,
        at: SocketAddr,
        paired: impl IntoIterator<Item = (LinkKey, SocketAddr)>,
    ) -> Result<Self, LinkError> {
        Self::open_with(secret, at, paired, |_, _| true, |_, _| None).await
    }

    /// `stays` says whether a connection that a paired machine dialled may stay. The machine hears it
    /// before it counts as connected. `gives` says so for one over which it wants to fetch files.
    pub(crate) async fn open_with(
        secret: &LinkSecret,
        at: SocketAddr,
        paired: impl IntoIterator<Item = (LinkKey, SocketAddr)>,
        stays: impl Fn(LinkKey, &endpoint::Connection) -> bool + Send + Sync + 'static,
        gives: impl Fn(LinkKey, &endpoint::Connection) -> Option<Turn> + Send + Sync + 'static,
    ) -> Result<Self, LinkError> {
        let open = |why: String| LinkError::Open { at, why };
        let paired = Paired::new(paired);
        let stranger = watch::Sender::new(None);
        let senders = Senders::Paired(paired.clone(), stranger.clone());
        let below = Transport::listen(at, senders).await;
        let (below, address) = below.map_err(|error| open(error.to_string()))?;
        let endpoint = endpoint(secret, below, &[ALPN, FILES]).hooks(paired.clone());
        let endpoint = endpoint.bind().await;
        let endpoint = endpoint.map_err(|error| open(error.to_string()))?;
        let (sender, arrived) = mpsc::channel(ARRIVING);
        let (asks, asked) = mpsc::channel(ARRIVING);
        let door = Arc::new(Door {
            arrived: sender,
            asks,
            stays: Box::new(stays),
            gives: Box::new(gives),
        });
        let mut arriving = JoinSet::new();
        arriving.spawn(let_in(endpoint.clone(), usize::MAX, move |incoming| {
            let_one_in(incoming, door.clone())
        }));
        Ok(Self {
            dialler: Dialler { endpoint, paired },
            address,
            key: secret.key(),
            arrived,
            asked,
            stranger,
            _arriving: arriving,
        })
    }

    pub fn key(&self) -> LinkKey {
        self.key
    }

    /// Where it listens, with the port that the system chose if `open` was given none.
    pub fn address(&self) -> SocketAddr {
        self.address
    }

    /// The address of the last one that was ignored.
    pub fn stranger(&self) -> watch::Receiver<Option<IpAddr>> {
        self.stranger.subscribe()
    }

    /// Also for a machine that has another address now. Its connections at the old one are closed,
    /// because nothing that comes from there is heard any more.
    pub fn pair(&self, peer: LinkKey, at: SocketAddr) {
        let mut paired = self.dialler.paired.lock();
        let known = paired.entry(peer).or_insert_with(|| Peer::new(at));
        let before = known.ip();
        known.at = at;
        if known.ip() != before {
            let connections = known.connections.clone();
            drop(paired);
            close_elsewhere(connections, at);
        }
    }

    /// Also closes its connections.
    pub fn unpair(&self, peer: &LinkKey) {
        let ended = self.dialler.paired.lock().remove(peer);
        close_all(&ended.map_or(Vec::new(), |it| it.connections), NOT_PAIRED);
    }

    /// Dials a machine at its address. Returns only once the other machine has let this one in. Closes
    /// the connections with it at other addresses: as long as there is one, iroh asks only there.
    pub async fn connect(&self, peer: LinkKey) -> Result<Connection, LinkError> {
        self.dialler.connect(peer).await
    }

    pub(crate) fn dialler(&self) -> Dialler {
        self.dialler.clone()
    }

    /// The next paired machine that connects.
    pub async fn accept(&mut self) -> Option<Connection> {
        self.arrived.recv().await
    }

    pub(crate) async fn accept_any(&mut self) -> Option<Arrived> {
        tokio::select! {
            arrived = self.arrived.recv() => arrived.map(Arrived::Link),
            asked = self.asked.recv() => asked.map(Arrived::Files),
        }
    }

    /// Tells the other machines, which would notice only after a while.
    pub async fn close(self) {
        self.dialler.endpoint.close().await;
    }
}

/// What every endpoint of bark has in common: nobody but `below` brings packets, and every key exchange
/// is safe against quantum computers.
pub(crate) fn endpoint(
    secret: &LinkSecret,
    below: Transport,
    alpns: &[&[u8]],
) -> endpoint::Builder {
    let mut provider = (*iroh::tls::default_provider()).clone();
    let is_safe = |name| name == NamedGroup::X25519MLKEM768;
    provider.kx_groups.retain(|group| is_safe(group.name()));
    Endpoint::builder(presets::Minimal)
        .relay_mode(RelayMode::Disabled)
        .crypto_provider(Arc::new(provider))
        .transport_config(settings(ROOM))
        // A ticket would let a later connection send before its handshake has ended.
        .max_tls_tickets(0)
        .secret_key(secret.iroh())
        .alpns(alpns.iter().map(|it| it.to_vec()).collect())
        .clear_ip_transports()
        .add_custom_transport(Arc::new(below))
}

/// Of every connection. `room` is what the other side may send on a stream before this one has read it. It
/// may open none until it is known who it is and what for: what nobody reads would lie in memory.
fn settings(room: u32) -> QuicTransportConfig {
    let silence = SILENCE.try_into().expect("15 seconds fit");
    QuicTransportConfig::builder()
        .max_idle_timeout(Some(silence))
        .max_concurrent_bidi_streams(0_u32.into())
        .max_concurrent_uni_streams(0_u32.into())
        .stream_receive_window(room.into())
        // Else it would hold 10 MB for a machine that takes nothing.
        .send_window(FILES_ROOM.into())
        // Bark never reads any, and they would pile up.
        .datagram_receive_buffer_size(None)
        // It would need a socket that never splits a packet. The smallest size always fits.
        .mtu_discovery_config(None)
        .build()
}

/// The part of a link that dials.
#[derive(Debug, Clone)]
pub(crate) struct Dialler {
    endpoint: Endpoint,
    paired: Paired,
}

impl Dialler {
    /// See [`Link::connect`].
    pub(crate) async fn connect(&self, peer: LinkKey) -> Result<Connection, LinkError> {
        let known = self.paired.lock().get(&peer).cloned();
        let Some(Peer { at, connections }) = known else {
            return Err(LinkError::NotPaired);
        };
        close_elsewhere(connections, at);
        let connecting = async {
            let to = TransportAddr::Custom(to_iroh(at));
            let to = EndpointAddr::from_parts(peer.iroh(), [to]);
            let connection = self.endpoint.connect(to, ALPN).await;
            let connection = connection.map_err(|error| failed(&error))?;
            let mut connection = Connection::begin(connection, peer).await?;
            connection.welcomed().await?;
            Ok(connection)
        };
        let connected = timeout(PATIENCE, connecting).await;
        // The pairing may have ended in the meantime.
        if !self.paired.lock().contains_key(&peer) {
            return Err(LinkError::NotPaired);
        }
        connected.unwrap_or(Err(LinkError::Silent))
    }

    /// Dials a machine to fetch the files of a message. Only for one that has a link: then its firewall
    /// lets this through.
    pub(crate) async fn files(
        &self,
        peer: LinkKey,
        message: MessageId,
    ) -> Result<Streams, LinkError> {
        let at = self.paired.lock().get(&peer).map(|it| it.at);
        let at = at.ok_or(LinkError::NotPaired)?;
        let connecting = async {
            let to = TransportAddr::Custom(to_iroh(at));
            let to = EndpointAddr::from_parts(peer.iroh(), [to]);
            let options = ConnectOptions::new().with_transport_config(settings(FILES_ROOM));
            let connecting = self.endpoint.connect_with_opts(to, FILES, options).await;
            let connecting = connecting.map_err(|_| LinkError::Lost)?;
            let connection = connecting.await.map_err(|error| not_connected(&error))?;
            Streams::begin(connection, message).await
        };
        let connected = timeout(PATIENCE, connecting).await;
        connected.unwrap_or(Err(LinkError::Silent))
    }
}

/// What a paired machine has begun.
#[derive(Debug)]
#[expect(clippy::large_enum_variant, reason = "there is one at a time")]
pub(crate) enum Arrived {
    Link(Connection),
    Files(Giving),
}

type Ask<T> = Box<dyn Fn(LinkKey, &endpoint::Connection) -> T + Send + Sync>;

/// Who may come in, and where they go then.
struct Door {
    arrived: mpsc::Sender<Connection>,
    asks: mpsc::Sender<Giving>,
    stays: Ask<bool>,
    gives: Ask<Option<Turn>>,
}

fn close_all(connections: &[WeakConnectionHandle], why: u32) {
    for connection in connections.iter().filter_map(WeakConnectionHandle::upgrade) {
        connection.close(why.into(), b"");
    }
}

/// Not those that have ended: a close would hide why, and what had still arrived.
fn close_elsewhere(mut connections: Vec<WeakConnectionHandle>, at: SocketAddr) {
    connections.retain(|connection| {
        let connection = connection.upgrade();
        connection.is_some_and(|it| it.close_reason().is_none() && !is_at(&it, at))
    });
    close_all(&connections, REPLACED);
}

pub(crate) fn is_at(connection: &endpoint::Connection, at: SocketAddr) -> bool {
    let is_there = |address: &TransportAddr| match address {
        TransportAddr::Custom(its) => *its == to_iroh(at),
        _ => false,
    };
    let paths = connection.paths();
    let mut paths = paths.iter();
    paths.any(|path| path.is_selected() && is_there(path.remote_addr()))
}

pub(crate) fn failed(error: &ConnectError) -> LinkError {
    match error {
        ConnectError::Connection { source, .. }
        | ConnectError::Connecting {
            source: ConnectingError::ConnectionError { source, .. },
            ..
        } => meaning(source),
        _ => LinkError::Lost,
    }
}

fn not_connected(error: &ConnectingError) -> LinkError {
    match error {
        ConnectingError::ConnectionError { source, .. } => meaning(source),
        _ => LinkError::Lost,
    }
}

/// Each on its own, so that nobody waits for a slow one. `let_one_in` is dropped after the last of
/// `at_most`, and whoever comes later is ignored: in iroh they would wait and take up memory.
pub(crate) async fn let_in<F: Future<Output = ()> + Send + 'static>(
    endpoint: Endpoint,
    mut at_most: usize,
    let_one_in: impl Fn(Incoming) -> F,
) {
    let mut let_one_in = Some(let_one_in);
    let mut arriving = JoinSet::new();
    let mut from: HashMap<task::Id, Option<IpAddr>> = HashMap::new();
    loop {
        if at_most == 0 && from.is_empty() {
            let_one_in = None;
        }
        tokio::select! {
            incoming = endpoint.accept() => {
                let Some(incoming) = incoming else { return };
                let Some(let_one_in) = let_one_in.as_ref().filter(|_| at_most > 0) else {
                    incoming.ignore();
                    continue;
                };
                // It has to show first that its address is real. Until then it costs nothing.
                if !incoming.remote_addr_validated() {
                    let _ = incoming.retry();
                    continue;
                }
                let its = ip_of(&incoming.remote_addr());
                let places = from.values().filter(|other| **other == its).count();
                if from.len() < ARRIVING && places < ARRIVING_FROM_ONE {
                    at_most -= 1;
                    let task = arriving.spawn(let_one_in(incoming));
                    from.insert(task.id(), its);
                } else {
                    incoming.ignore();
                }
            }
            Some(ended) = arriving.join_next_with_id() => {
                let task = ended.map_or_else(|error| error.id(), |(task, ())| task);
                from.remove(&task);
            }
        }
    }
}

pub(crate) fn ip_of(from: &IncomingAddr) -> Option<IpAddr> {
    match from {
        IncomingAddr::Custom(at) => from_iroh(at).map(|at| at.ip()),
        _ => None,
    }
}

async fn let_one_in(incoming: Incoming, door: Arc<Door>) {
    let arrived = timeout(PATIENCE, async {
        let connection = incoming.await.ok()?;
        let peer = key_of(&connection)?;
        if connection.alpn() == FILES {
            let Some(turn) = (door.gives)(peer, &connection) else {
                connection.close(BUSY.into(), b"");
                return None;
            };
            return Giving::begin(connection, turn)
                .await
                .ok()
                .map(Arrived::Files);
        }
        if !(door.stays)(peer, &connection) {
            connection.close(REPLACED.into(), b"");
            return None;
        }
        let connection = Connection::begin(connection, peer).await.ok()?;
        Some(Arrived::Link(connection))
    });
    match arrived.await {
        Ok(Some(Arrived::Link(connection))) => drop(door.arrived.send(connection).await),
        Ok(Some(Arrived::Files(giving))) => drop(door.asks.send(giving).await),
        _ => {}
    }
}

pub(crate) fn key_of(connection: &endpoint::Connection) -> Option<LinkKey> {
    connection.remote_id().to_string().parse().ok()
}

#[derive(Debug, Clone)]
struct Peer {
    at: SocketAddr,
    connections: Vec<WeakConnectionHandle>,
}

impl Peer {
    fn new(at: SocketAddr) -> Self {
        let connections = Vec::new();
        Self { at, connections }
    }

    fn ip(&self) -> IpAddr {
        self.at.ip().to_canonical()
    }
}

/// The machines that may connect.
#[derive(Debug, Clone)]
pub(crate) struct Paired(Arc<Mutex<HashMap<LinkKey, Peer>>>);

impl Paired {
    pub(crate) fn new(paired: impl IntoIterator<Item = (LinkKey, SocketAddr)>) -> Self {
        let paired = paired.into_iter().map(|(key, at)| (key, Peer::new(at)));
        Self(Arc::new(Mutex::new(paired.collect())))
    }

    /// Whether one of them is at `ip`.
    pub(crate) fn has(&self, ip: IpAddr) -> bool {
        self.lock().values().any(|peer| peer.ip() == ip)
    }

    fn lock(&self) -> MutexGuard<'_, HashMap<LinkKey, Peer>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl EndpointHooks for Paired {
    /// Runs before anything of the connection reaches bark.
    async fn after_handshake<'a>(
        &'a self,
        connection: &'a endpoint::Connection,
    ) -> AfterHandshakeOutcome {
        let mut paired = self.lock();
        let peer = key_of(connection);
        let Some(Peer { connections, .. }) = peer.and_then(|peer| paired.get_mut(&peer)) else {
            return AfterHandshakeOutcome::Reject {
                error_code: NOT_PAIRED.into(),
                reason: Vec::new(),
            };
        };
        connections.retain(|old| old.upgrade().is_some());
        // So that the end of the pairing finds it.
        connections.push(connection.weak_handle());
        AfterHandshakeOutcome::Accept
    }
}
