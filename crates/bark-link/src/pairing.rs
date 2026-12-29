use std::net::SocketAddr;
use std::sync::Arc;

use bark_proto::{
    Introduction, MachineKey, PAIRING_ALPN, PAIRING_MAX, PairingRequest, PairingSecret, SigningKey,
};
use iroh::endpoint::{Connection, ConnectionError, Incoming};
use iroh::{Endpoint, EndpointAddr, TransportAddr};
use tokio::sync::{mpsc, watch};
use tokio::task::JoinSet;
use tokio::time::timeout;

use crate::connection::meaning;
use crate::link::{PATIENCE, Paired, endpoint, failed, ip_of, key_of, let_in};
use crate::transport::{Senders, Transport, holds_everywhere, to_iroh};
use crate::{Code, LinkError, LinkKey, LinkSecret};

/// Why a connection was closed. 0 is not used, because iroh says that when one is only dropped.
const REFUSED: u32 = 1;
const OTHER_ADDRESS: u32 = 2;
const BROKEN: u32 = 3;
/// The machine that asked has stored the pairing.
const CONFIRMED: u32 = 4;

/// How many may connect to one port. iroh keeps every key that it ever finished a handshake with.
const ATTEMPTS: usize = 200;

/// How many that asked may wait for an answer.
const WAITING: usize = 8;

/// The other machine of a pairing, after both have proved who they are.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Partner {
    pub link: LinkKey,
    /// What its messages are signed with.
    pub machine: MachineKey,
    /// Where its link listens.
    pub address: SocketAddr,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum JoinError {
    #[error("this machine cannot pair with itself")]
    Itself,
    #[error("the code is wrong, too old, or was used already")]
    Refused,
    #[error("the other machine sees this one at another address than the one its link listens on")]
    OtherAddress,
    #[error("the other machine gave an answer that does not fit")]
    Answer,
    #[error(transparent)]
    Link(#[from] LinkError),
}

/// The port that is open while an invite is. It is apart from the link, which never lets a stranger in.
#[derive(Debug)]
pub struct PairingPort {
    endpoint: Endpoint,
    code: Code,
    asked: mpsc::Receiver<Ask>,
    too_many: watch::Receiver<bool>,
    /// Ends when this is dropped.
    _arriving: JoinSet<()>,
}

/// A machine that asks to be paired. It holds the keys that it names, and is where it says. Whether its
/// secret is the right one is still to be found out.
#[derive(Debug)]
pub struct Ask {
    own: LinkKey,
    partner: Partner,
    secret: PairingSecret,
    connection: Connection,
}

/// The other machine has paired with this one. It waits to hear that this one has stored it too.
#[derive(Debug)]
pub struct Joined {
    partner: Partner,
    connection: Connection,
    endpoint: Endpoint,
}

impl PairingPort {
    /// For the machine with `secret`, on an address that others can reach. With a new code.
    pub async fn open(secret: &LinkSecret, at: SocketAddr) -> Result<Self, LinkError> {
        let (full, too_many) = watch::channel(false);
        let senders = Senders::Anybody(Arc::default(), full);
        let (endpoint, address) = bind(secret, at, senders).await?;
        let own = secret.key();
        let (sender, asked) = mpsc::channel(WAITING);
        let mut arriving = JoinSet::new();
        arriving.spawn(let_in(endpoint.clone(), ATTEMPTS, move |incoming| {
            let sender = sender.clone();
            async move {
                if let Ok(Some(ask)) = timeout(PATIENCE, Ask::hear(own, incoming)).await {
                    let _ = sender.send(ask).await;
                }
            }
        }));
        Ok(Self {
            endpoint,
            code: Code::new(address, own),
            asked,
            too_many,
            _arriving: arriving,
        })
    }

    pub fn code(&self) -> Code {
        self.code.clone()
    }

    /// `None` when too many others came. Then only another port helps.
    pub async fn next(&mut self) -> Option<Ask> {
        tokio::select! {
            biased;
            ask = self.asked.recv() => ask,
            _ = self.too_many.wait_for(|too_many| *too_many) => None,
        }
    }

    pub async fn close(self) {
        self.endpoint.close().await;
    }
}

impl Ask {
    async fn hear(own: LinkKey, incoming: Incoming) -> Option<Self> {
        let from = ip_of(&incoming.remote_addr())?;
        let connection = incoming.await.ok()?;
        let peer = key_of(&connection)?;
        let request = hear(&connection).await;
        let request = request.and_then(|json| PairingRequest::decode(&json).ok());
        let is_its_own =
            |it: &PairingRequest| it.from.verify(peer.as_bytes(), own.as_bytes()).is_ok();
        let Some(PairingRequest { secret, from: its }) = request.filter(is_its_own) else {
            connection.close(REFUSED.into(), b"");
            return None;
        };
        let address = its.address;
        if address.ip() != from || !holds_everywhere(from) || address.port() == 0 {
            connection.close(OTHER_ADDRESS.into(), b"");
            return None;
        }
        Some(Self {
            own,
            partner: Partner {
                link: peer,
                machine: its.machine,
                address,
            },
            secret,
            connection,
        })
    }

    pub fn partner(&self) -> Partner {
        self.partner
    }

    pub fn secret(&self) -> &PairingSecret {
        &self.secret
    }

    /// Says who this machine is and where its link listens. Call it only when the pairing is stored.
    /// Returns whether the other machine has stored it too, which takes up to 10 seconds. Call `next`
    /// meanwhile: a machine that lost the answer asks again.
    pub async fn accept(self, signs: &SigningKey, link: SocketAddr) -> bool {
        let peer = self.partner.link;
        let answer = signs.introduce(self.own.as_bytes(), peer.as_bytes(), link);
        let confirmed = timeout(PATIENCE, async {
            say(&self.connection, &answer.encode()).await?;
            Some(self.connection.closed().await)
        });
        matches!(confirmed.await, Ok(Some(ConnectionError::ApplicationClosed(closed)))
            if closed.error_code == CONFIRMED.into())
    }

    /// The same words for a code that is wrong, was used or is too old, so that nobody learns which.
    pub fn refuse(self) {
        self.connection.close(REFUSED.into(), b"");
    }
}

/// Asks the machine in `code` to pair. `link` is where the link of this one listens.
pub async fn join(
    secret: &LinkSecret,
    signs: &SigningKey,
    link: SocketAddr,
    code: &Code,
) -> Result<Joined, JoinError> {
    let (own, peer) = (secret.key(), code.key());
    if own == peer {
        return Err(JoinError::Itself);
    }
    // The other machine has to see where the link of this one is.
    let at = SocketAddr::new(link.ip(), 0);
    let only = Paired::new([(peer, code.address())]);
    let (endpoint, _) = bind(secret, at, Senders::Paired(only, watch::Sender::new(None))).await?;
    let asking = async {
        let to = TransportAddr::Custom(to_iroh(code.address()));
        let to = EndpointAddr::from_parts(peer.iroh(), [to]);
        let connection = endpoint.connect(to, PAIRING_ALPN).await;
        let connection = connection.map_err(|error| failed(&error))?;
        let request = PairingRequest {
            secret: code.secret().clone(),
            from: signs.introduce(own.as_bytes(), peer.as_bytes(), link),
        };
        say(&connection, &request.encode()).await;
        let Some(answer) = hear(&connection).await else {
            return Err(why(&connection));
        };
        let answer = Introduction::decode(&answer).ok().filter(|its| {
            let is_its_own = its.verify(peer.as_bytes(), own.as_bytes()).is_ok();
            is_its_own && its.address.ip() == code.address().ip() && its.address.port() != 0
        });
        let Some(Introduction {
            machine, address, ..
        }) = answer
        else {
            connection.close(BROKEN.into(), b"");
            return Err(JoinError::Answer);
        };
        let partner = Partner {
            link: peer,
            machine,
            address,
        };
        Ok((partner, connection))
    };
    match timeout(PATIENCE, asking).await {
        Ok(Ok((partner, connection))) => Ok(Joined {
            partner,
            connection,
            endpoint,
        }),
        failed => {
            endpoint.close().await;
            Err(failed.map_or(LinkError::Silent.into(), |failed| failed.unwrap_err()))
        }
    }
}

impl Joined {
    pub fn partner(&self) -> Partner {
        self.partner
    }

    /// Call it when the pairing is stored. The code cannot be used again afterwards.
    pub async fn confirm(self) {
        self.connection.close(CONFIRMED.into(), b"");
        self.endpoint.close().await;
    }
}

async fn bind(
    secret: &LinkSecret,
    at: SocketAddr,
    senders: Senders,
) -> Result<(Endpoint, SocketAddr), LinkError> {
    let open = |why: String| LinkError::Open { at, why };
    let below = Transport::listen(at, senders).await;
    let (below, address) = below.map_err(|error| open(error.to_string()))?;
    let endpoint = endpoint(secret, below, &[PAIRING_ALPN]).bind().await;
    Ok((endpoint.map_err(|error| open(error.to_string()))?, address))
}

/// Everything that this side has to say.
async fn say(connection: &Connection, bytes: &[u8]) -> Option<()> {
    let mut stream = connection.open_uni().await.ok()?;
    stream.write_all(bytes).await.ok()?;
    stream.finish().ok()
}

/// Everything that the other side has to say.
async fn hear(connection: &Connection) -> Option<Vec<u8>> {
    connection.set_max_concurrent_uni_streams(1_u32.into());
    let mut stream = connection.accept_uni().await.ok()?;
    stream.read_to_end(PAIRING_MAX).await.ok()
}

fn why(connection: &Connection) -> JoinError {
    match connection.close_reason() {
        // The numbers mean something else on the link.
        Some(ConnectionError::ApplicationClosed(closed)) => {
            let number = closed.error_code;
            if number == REFUSED.into() {
                JoinError::Refused
            } else if number == OTHER_ADDRESS.into() {
                JoinError::OtherAddress
            } else {
                LinkError::Lost.into()
            }
        }
        Some(reason) => meaning(&reason).into(),
        // It said more than anybody has to say.
        None => JoinError::Answer,
    }
}
