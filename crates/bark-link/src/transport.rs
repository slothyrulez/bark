//! bark's own UDP socket below iroh, because iroh answers strangers before it asks anybody.

use std::collections::HashSet;
use std::io;
use std::net::{IpAddr, Ipv6Addr, SocketAddr};
use std::sync::{Arc, Mutex, PoisonError};
use std::task::{Context, Poll, ready};

use iroh::endpoint::transports::{
    CustomEndpoint, CustomSender, CustomTransport, RecvInfo, Transmit,
};
use iroh_base::CustomAddr;
use n0_watcher::{Direct, Watchable};
use noq_udp::RecvMeta;
use tokio::io::ReadBuf;
use tokio::net::UdpSocket;
use tokio::sync::watch;

use crate::link::Paired;

/// Tells our addresses from those of other transports, of which there are none.
const KIND: u64 = u64::from_be_bytes(*b"bark udp");

/// How many strangers' packets it ignores before iroh gets to do something else.
const IGNORED: usize = 32;

/// How many addresses may reach an endpoint that is open to everybody. iroh keeps every address that it
/// ever got a packet from, until the endpoint is gone.
const ADDRESSES: usize = 1000;

/// From whom packets are taken. Nobody else gets an answer.
#[derive(Debug, Clone)]
pub(crate) enum Senders {
    /// Those at the address of a paired machine, and the last one that was ignored.
    Paired(Paired, watch::Sender<Option<IpAddr>>),
    /// The first `ADDRESSES` that there are, and whether there was one more.
    Anybody(Arc<Mutex<HashSet<SocketAddr>>>, watch::Sender<bool>),
}

impl Senders {
    fn has(&self, sender: SocketAddr) -> bool {
        match self {
            Self::Paired(paired, stranger) => {
                let ip = sender.ip().to_canonical();
                let is_paired = paired.has(ip);
                if !is_paired {
                    stranger.send_replace(Some(ip));
                }
                is_paired
            }
            Self::Anybody(known, too_many) => {
                let mut known = known.lock().unwrap_or_else(PoisonError::into_inner);
                let has =
                    known.contains(&sender) || known.len() < ADDRESSES && known.insert(sender);
                if !has {
                    too_many.send_replace(true);
                }
                has
            }
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) struct Transport {
    socket: Arc<UdpSocket>,
    /// It never changes, but iroh wants to watch it.
    own: Watchable<Vec<CustomAddr>>,
    senders: Senders,
}

impl Transport {
    pub(crate) async fn listen(at: SocketAddr, senders: Senders) -> io::Result<(Self, SocketAddr)> {
        if !holds_everywhere(at.ip()) {
            let why = "it has to be one address of this machine that holds on every interface";
            return Err(io::Error::other(why));
        }
        let socket = Arc::new(UdpSocket::bind(at).await?);
        // Until the runtime has seen that it can send, it would refuse to, and the first packet be lost.
        socket.writable().await?;
        let at = socket.local_addr()?;
        let below = Self {
            socket,
            own: Watchable::new(vec![to_iroh(at)]),
            senders,
        };
        Ok((below, at))
    }
}

impl CustomTransport for Transport {
    fn bind(&self) -> io::Result<Box<dyn CustomEndpoint>> {
        Ok(Box::new(self.clone()))
    }
}

impl CustomEndpoint for Transport {
    fn watch_local_addrs(&self) -> Direct<Vec<CustomAddr>> {
        self.own.watch()
    }

    fn create_sender(&self) -> Arc<dyn CustomSender> {
        Arc::new(self.clone())
    }

    /// One packet each time.
    fn poll_recv(
        &mut self,
        context: &mut Context,
        buffers: &mut [io::IoSliceMut<'_>],
        about: &mut [RecvMeta],
        from: &mut [RecvInfo],
    ) -> Poll<io::Result<usize>> {
        for _ in 0..IGNORED {
            let mut packet = ReadBuf::new(&mut buffers[0]);
            // An error is about one packet, never about the socket. An `Err` here would end the link.
            let Ok(sender) = ready!(self.socket.poll_recv_from(context, &mut packet)) else {
                continue;
            };
            if !self.senders.has(sender) {
                continue;
            }
            let length = packet.filled().len();
            about[0] = RecvMeta::default();
            (about[0].len, about[0].stride) = (length, length);
            from[0] = RecvInfo::new(to_iroh(sender), None);
            return Poll::Ready(Ok(1));
        }
        context.waker().wake_by_ref();
        Poll::Pending
    }
}

impl CustomSender for Transport {
    /// There is no other transport.
    fn is_valid_send_addr(&self, _: &CustomAddr) -> bool {
        true
    }

    /// What cannot be sent at once is lost, as on any network, and QUIC sends it again.
    fn poll_send(
        &self,
        _: &mut Context,
        to: &CustomAddr,
        _: Option<&CustomAddr>,
        packet: &Transmit<'_>,
    ) -> Poll<io::Result<()>> {
        if let Some(to) = from_iroh(to) {
            let _ = self.socket.try_send_to(packet.contents, to);
        }
        Poll::Ready(Ok(()))
    }
}

/// Whether it is one address, on every interface. Only on such a one can the link listen.
pub fn holds_everywhere(ip: IpAddr) -> bool {
    // A link-local address is one only together with an interface, and those come and go.
    let is_link_local = matches!(ip, IpAddr::V6(ip) if ip.is_unicast_link_local());
    !ip.to_canonical().is_unspecified() && !is_link_local
}

/// Always as IPv6, and without an interface.
pub(crate) fn ip_bytes(ip: IpAddr) -> [u8; 16] {
    match ip {
        IpAddr::V4(ip) => ip.to_ipv6_mapped().octets(),
        IpAddr::V6(ip) => ip.octets(),
    }
}

pub(crate) fn to_iroh(at: SocketAddr) -> CustomAddr {
    let mut bytes = [0; 18];
    bytes[..16].copy_from_slice(&ip_bytes(at.ip()));
    bytes[16..].copy_from_slice(&at.port().to_be_bytes());
    CustomAddr::from_parts(KIND, &bytes)
}

pub(crate) fn from_iroh(address: &CustomAddr) -> Option<SocketAddr> {
    let (ip, port) = address.data().split_first_chunk::<16>()?;
    let port = u16::from_be_bytes(port.try_into().ok()?);
    let at = SocketAddr::new(Ipv6Addr::from(*ip).to_canonical(), port);
    (address.id() == KIND).then_some(at)
}
