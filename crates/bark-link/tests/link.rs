//! Two real endpoints on this machine, and strangers made with iroh itself.

use std::net::SocketAddr;
use std::process::Command;
use std::sync::Arc;
use std::time::{Duration, Instant};

use bark_link::{Connection, Link, LinkError, LinkKey, LinkSecret};
use bark_proto::{ALPN, Draft, FRAME_MAX, Frame, FrameError, MessageId, SigningKey, Text};
use bark_testkit::network::{Network, Weather};
use bark_testkit::wait::{DEADLINE, LONG};
use iroh::endpoint::{ConnectionError, QuicTransportConfig, presets};
use iroh::{Endpoint, EndpointAddr, EndpointId, RelayMode, SecretKey};
use rustls::NamedGroup;
use rustls::crypto::{ActiveKeyExchange, CompletedKeyExchange, CryptoProvider, SupportedKxGroup};
use tokio::net::UdpSocket;
use tokio::task::JoinSet;
use tokio::time::timeout;

/// For what will come.
const SOON: Duration = DEADLINE;

fn at(ip: &str) -> SocketAddr {
    SocketAddr::new(ip.parse().unwrap(), 0)
}

fn anywhere() -> SocketAddr {
    at("127.0.0.1")
}

fn confirmed() -> Frame {
    let id = MessageId::random();
    Frame::Confirmed { id }
}

/// Two machines that are paired with each other.
async fn pair() -> (Link, Link) {
    let (a, b) = (LinkSecret::generate(), LinkSecret::generate());
    let one = Link::open(&a, anywhere(), [(b.key(), anywhere())])
        .await
        .unwrap();
    let other = Link::open(&b, anywhere(), [(a.key(), anywhere())])
        .await
        .unwrap();
    (one, other)
}

/// Dials it at an address that may be new.
async fn dial(link: &Link, peer: LinkKey, at: SocketAddr) -> Result<Connection, LinkError> {
    link.pair(peer, at);
    link.connect(peer).await
}

async fn accepted(link: &mut Link) -> Connection {
    let accepted = timeout(SOON, link.accept()).await;
    accepted.expect("in time").expect("the link is open")
}

async fn connected() -> (Link, Link, Connection, Connection) {
    let (one, mut other) = pair().await;
    let (key, at) = (other.key(), other.address());
    let (dialled, taken) = tokio::join!(dial(&one, key, at), accepted(&mut other));
    (one, other, dialled.unwrap(), taken)
}

/// A machine that bark did not make, with any key exchange and protocol.
async fn stranger(secret: [u8; 32], groups: &[NamedGroup], alpn: &[u8]) -> Endpoint {
    let mut provider = (*iroh::tls::default_provider()).clone();
    provider
        .kx_groups
        .retain(|group| groups.contains(&group.name()));
    stranger_with(secret, provider, alpn).await
}

async fn stranger_with(secret: [u8; 32], provider: CryptoProvider, alpn: &[u8]) -> Endpoint {
    Endpoint::builder(presets::Minimal)
        .relay_mode(RelayMode::Disabled)
        .crypto_provider(Arc::new(provider))
        .secret_key(SecretKey::from_bytes(&secret))
        .clear_ip_transports()
        .bind_addr(anywhere())
        .unwrap()
        .alpns(vec![alpn.to_vec()])
        .bind()
        .await
        .unwrap()
}

/// Its answers in the key exchange are too short.
#[derive(Debug)]
struct Broken(&'static dyn SupportedKxGroup);

impl SupportedKxGroup for Broken {
    fn start(&self) -> Result<Box<dyn ActiveKeyExchange>, rustls::Error> {
        self.0.start()
    }

    fn start_and_complete(&self, peer: &[u8]) -> Result<CompletedKeyExchange, rustls::Error> {
        let mut answer = self.0.start_and_complete(peer)?;
        answer.pub_key.pop();
        Ok(answer)
    }

    fn name(&self) -> NamedGroup {
        self.0.name()
    }
}

const BOTH: &[NamedGroup] = &[NamedGroup::X25519MLKEM768, NamedGroup::X25519];

fn address(link: &Link) -> EndpointAddr {
    let id = EndpointId::from_bytes(link.key().as_bytes()).unwrap();
    EndpointAddr::new(id).with_ip_addr(link.address())
}

/// Connects from a thread of its own, which then stops without a word.
fn dies_after_connecting(secret: [u8; 32], to: EndpointAddr) {
    std::thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build();
        runtime.unwrap().block_on(async {
            let peer = stranger(secret, BOTH, ALPN).await;
            let _connection = peer.connect(to, ALPN).await.unwrap();
            tokio::time::sleep(Duration::from_millis(500)).await;
            loop {
                std::thread::park();
            }
        });
    });
}

/// The first thing that a peer says, if it lets us in at all.
async fn first_byte(endpoint: &Endpoint, to: EndpointAddr, alpn: &[u8]) -> Option<u8> {
    let connection = endpoint.connect(to, alpn).await.ok()?;
    let mut stream = connection.accept_uni().await.ok()?;
    let mut byte = [0];
    stream.read_exact(&mut byte).await.ok()?;
    Some(byte[0])
}

#[tokio::test]
async fn frames_arrive_in_order_both_ways() {
    let (one, other, mut dialled, mut taken) = connected().await;
    assert_eq!((dialled.peer(), taken.peer()), (other.key(), one.key()));
    for (from, to) in [(0, 1), (1, 0)] {
        let ends = [&mut dialled, &mut taken];
        let frames: Vec<_> = (0..50).map(|_| confirmed()).collect();
        for frame in &frames {
            ends[from].send(frame).await.unwrap();
        }
        for frame in frames {
            let got = timeout(SOON, ends[to].receive()).await.unwrap();
            assert_eq!(got.unwrap(), frame);
        }
    }
}

#[tokio::test]
async fn a_machine_that_is_not_paired_is_not_let_in() {
    let (_, mut other) = pair().await;
    let stranger = stranger([7; 32], BOTH, ALPN).await;
    let said = timeout(SOON, first_byte(&stranger, address(&other), ALPN)).await;
    assert_eq!(said.unwrap(), None);
    let taken = timeout(Duration::from_millis(500), other.accept()).await;
    assert!(taken.is_err(), "nobody is told about it");
}

/// The same machine as in the test above, but paired.
#[tokio::test]
async fn a_paired_machine_is_let_in_whoever_made_it() {
    let secret = LinkSecret::from_bytes(&[7; 32]);
    let own = LinkSecret::generate();
    let mut link = Link::open(&own, anywhere(), [(secret.key(), anywhere())])
        .await
        .unwrap();
    let friend = stranger([7; 32], BOTH, ALPN).await;
    let to = address(&link);
    let (said, taken) = tokio::join!(first_byte(&friend, to, ALPN), accepted(&mut link));
    assert!(said.is_some());
    assert_eq!(taken.peer(), secret.key());
}

#[tokio::test]
async fn without_the_post_quantum_exchange_there_is_no_connection() {
    let secret = LinkSecret::from_bytes(&[8; 32]);
    let own = LinkSecret::generate();
    let link = Link::open(&own, anywhere(), [(secret.key(), anywhere())])
        .await
        .unwrap();
    let old = stranger([8; 32], &[NamedGroup::X25519], ALPN).await;
    let said = timeout(SOON, first_byte(&old, address(&link), ALPN)).await;
    assert_eq!(said.unwrap(), None, "it dials");
    let at = old.bound_sockets()[0];
    let dialled = timeout(SOON, async {
        tokio::select! {
            dialled = dial(&link, secret.key(), at) => dialled,
            () = async { while let Some(incoming) = old.accept().await { let _ = incoming.await; } } => unreachable!(),
        }
    });
    assert_eq!(dialled.await.unwrap().unwrap_err(), LinkError::Lost);
}

#[tokio::test]
async fn another_protocol_is_refused() {
    let secret = LinkSecret::from_bytes(&[9; 32]);
    let own = LinkSecret::generate();
    let link = Link::open(&own, anywhere(), [(secret.key(), anywhere())])
        .await
        .unwrap();
    for version in [b"bark/3", b"bark/6"] {
        let other = stranger([9; 32], BOTH, version).await;
        let said = timeout(SOON, first_byte(&other, address(&link), version)).await;
        assert_eq!(said.unwrap(), None);
    }
}

#[tokio::test]
async fn it_dials_only_paired_machines() {
    let (one, _) = pair().await;
    let unknown = LinkSecret::generate().key();
    let dialled = one.connect(unknown).await;
    assert!(matches!(dialled, Err(LinkError::NotPaired)), "{dialled:?}");
}

/// Somebody else is at the address.
#[tokio::test]
async fn it_connects_only_to_the_key_it_dials() {
    let (a, b, c) = (
        LinkSecret::generate(),
        LinkSecret::generate(),
        LinkSecret::generate(),
    );
    let one = Link::open(
        &a,
        anywhere(),
        [(b.key(), anywhere()), (c.key(), anywhere())],
    )
    .await
    .unwrap();
    let other = Link::open(&c, anywhere(), [(a.key(), anywhere())])
        .await
        .unwrap();
    let dialled = timeout(SOON, dial(&one, b.key(), other.address())).await;
    let dialled = dialled.unwrap();
    assert!(
        matches!(dialled, Err(LinkError::OtherMachine)),
        "{dialled:?}"
    );
}

/// It speaks only a later version.
#[tokio::test]
async fn it_says_when_the_other_side_speaks_another_protocol() {
    let secret = LinkSecret::from_bytes(&[10; 32]);
    let own = LinkSecret::generate();
    let link = Link::open(&own, anywhere(), [(secret.key(), anywhere())])
        .await
        .unwrap();
    let newer = stranger([10; 32], BOTH, b"bark/6").await;
    let at = newer.bound_sockets()[0];
    let answering = async {
        while let Some(incoming) = newer.accept().await {
            let _ = incoming.await;
        }
    };
    let dialled = tokio::select! {
        dialled = dial(&link, secret.key(), at) => dialled,
        () = answering => unreachable!(),
    };
    assert!(
        matches!(dialled, Err(LinkError::OtherProtocol)),
        "{dialled:?}"
    );
}

/// This side ends the connection, but not because of the key.
#[tokio::test]
async fn only_a_wrong_key_makes_it_another_machine() {
    let secret = LinkSecret::from_bytes(&[14; 32]);
    let own = LinkSecret::generate();
    let link = Link::open(&own, anywhere(), [(secret.key(), anywhere())])
        .await
        .unwrap();
    let mut provider = (*iroh::tls::default_provider()).clone();
    for group in &mut provider.kx_groups {
        *group = Box::leak(Box::new(Broken(*group)));
    }
    let broken = stranger_with([14; 32], provider, ALPN).await;
    let at = broken.bound_sockets()[0];
    let answering = async {
        // Kept open, so that only the broken exchange can end one.
        let mut kept = Vec::new();
        while let Some(incoming) = broken.accept().await {
            kept.push(incoming.await);
        }
    };
    let dialled = timeout(SOON, async {
        tokio::select! {
            dialled = dial(&link, secret.key(), at) => dialled,
            () = answering => unreachable!(),
        }
    });
    assert_eq!(dialled.await.unwrap().unwrap_err(), LinkError::Lost);
}

#[tokio::test]
async fn a_pairing_may_end_while_it_dials() {
    let mute = LinkSecret::from_bytes(&[11; 32]);
    let own = LinkSecret::generate();
    let link = Link::open(&own, anywhere(), [(mute.key(), anywhere())])
        .await
        .unwrap();
    let peer = stranger([11; 32], BOTH, ALPN).await;
    let at = peer.bound_sockets()[0];
    let key = mute.key();
    let ending = async {
        // It says nothing, so the other side still waits.
        let _held = peer.accept().await.unwrap().await.unwrap();
        link.unpair(&key);
        std::future::pending::<()>().await;
    };
    let dialled = timeout(SOON, async {
        tokio::select! {
            dialled = dial(&link, key, at) => dialled,
            () = ending => unreachable!(),
        }
    });
    let dialled = dialled.await.unwrap();
    assert!(matches!(dialled, Err(LinkError::NotPaired)), "{dialled:?}");
}

/// Its old address does not answer any more, and nobody has noticed yet.
#[tokio::test]
async fn it_finds_a_machine_at_its_new_address() {
    let secret = LinkSecret::from_bytes(&[12; 32]);
    let own = LinkSecret::generate();
    let mut link = Link::open(&own, anywhere(), [(secret.key(), anywhere())])
        .await
        .unwrap();
    dies_after_connecting([12; 32], address(&link));
    let _old = accepted(&mut link).await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    let mut moved = Link::open(&secret, anywhere(), [(own.key(), anywhere())])
        .await
        .unwrap();
    let at = moved.address();
    let (dialled, _taken) = tokio::join!(
        timeout(SOON, dial(&link, secret.key(), at)),
        accepted(&mut moved)
    );
    dialled.unwrap().unwrap();
}

/// The handshake ends before the other side looks at who it is, so it proves nothing.
#[tokio::test]
async fn it_is_connected_only_once_the_other_side_says_so() {
    let (a, b) = (LinkSecret::generate(), LinkSecret::generate());
    let one = Link::open(&a, anywhere(), [(b.key(), anywhere())])
        .await
        .unwrap();
    // It is not paired with `one`, but with somebody else who is there.
    let somebody = LinkSecret::generate().key();
    let other = Link::open(&b, anywhere(), [(somebody, anywhere())])
        .await
        .unwrap();
    let dialled = timeout(SOON, dial(&one, b.key(), other.address())).await;
    assert_eq!(dialled.unwrap().unwrap_err(), LinkError::Refused);

    let silent = LinkSecret::from_bytes(&[6; 32]);
    let own = LinkSecret::generate();
    let link = Link::open(&own, anywhere(), [(silent.key(), anywhere())])
        .await
        .unwrap();
    let mute = stranger([6; 32], BOTH, ALPN).await;
    let at = mute.bound_sockets()[0];
    let taking = async { mute.accept().await.unwrap().await.unwrap() };
    tokio::select! {
        dialled = dial(&link, silent.key(), at) => panic!("{dialled:?}"),
        () = async { let _held = taking.await; tokio::time::sleep(Duration::from_secs(1)).await } => {}
    }
}

#[tokio::test]
async fn a_pairing_that_ends_closes_the_connection() {
    let (one, mut other, mut dialled, _taken) = connected().await;
    other.unpair(&one.key());
    let got = timeout(SOON, dialled.receive()).await;
    assert!(got.unwrap().is_err());
    // Its address is not known any more either.
    let again = dial(&one, other.key(), other.address()).await;
    assert_eq!(again.unwrap_err(), LinkError::Silent);
    other.pair(one.key(), anywhere());
    let (key, at) = (other.key(), other.address());
    let (again, _) = tokio::join!(dial(&one, key, at), accepted(&mut other));
    again.unwrap();
}

/// Each has more to say than the other has room for.
#[tokio::test]
async fn both_can_say_a_lot_at_once() {
    const MANY: usize = 30_000;
    let (_one, _other, dialled, taken) = connected().await;
    let talk = async |connection: Connection| {
        let (mut sender, mut receiver) = connection.split();
        let sending = async {
            for _ in 0..MANY {
                sender.send(&confirmed()).await.unwrap();
            }
        };
        let receiving = async {
            for _ in 0..MANY {
                receiver.receive().await.unwrap();
            }
        };
        tokio::join!(sending, receiving);
        // Who hangs up first would cut off the other.
        (sender, receiver)
    };
    let both = async { tokio::join!(talk(dialled), talk(taken)) };
    let _open = timeout(LONG, both).await.unwrap();
}

/// Both sides may decide to dial, one a little later.
#[tokio::test]
async fn dialling_back_leaves_the_connection_alone() {
    let (mut one, other, mut dialled, mut taken) = connected().await;
    let (key, at) = (one.key(), one.address());
    let (back, _back) = tokio::join!(dial(&other, key, at), accepted(&mut one));
    let _back_too = back.unwrap();
    dialled.send(&confirmed()).await.unwrap();
    timeout(SOON, taken.receive()).await.unwrap().unwrap();
}

/// One machine that gets a second address.
#[tokio::test]
async fn it_says_when_a_newer_connection_took_its_place() {
    let (a, b) = (LinkSecret::generate(), LinkSecret::generate());
    let one = Link::open(&a, anywhere(), [(b.key(), anywhere())])
        .await
        .unwrap();
    let mut open = Vec::new();
    for ip in PAIR {
        let mut other = Link::open(&b, at(ip), [(a.key(), anywhere())])
            .await
            .unwrap();
        let at = other.address();
        let (dialled, taken) = tokio::join!(dial(&one, b.key(), at), accepted(&mut other));
        open.push((dialled.unwrap(), taken, other));
    }
    let got = timeout(SOON, open[0].1.receive()).await.unwrap();
    assert_eq!(got, Err(LinkError::Replaced));
    open[1].0.send(&confirmed()).await.unwrap();
    timeout(SOON, open[1].1.receive()).await.unwrap().unwrap();
}

/// A connection that works only one way would lose messages without a word.
#[tokio::test]
async fn it_closes_when_either_half_is_dropped() {
    for drops_the_sender in [true, false] {
        let (_one, _other, mut dialled, taken) = connected().await;
        let (sender, receiver) = taken.split();
        let _kept = match drops_the_sender {
            true => {
                drop(sender);
                (None, Some(receiver))
            }
            false => {
                drop(receiver);
                (Some(sender), None)
            }
        };
        // It has not received anything yet, so only a close can tell it.
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert_eq!(dialled.send(&confirmed()).await, Err(LinkError::Lost));
        let got = timeout(SOON, dialled.receive()).await.unwrap();
        assert_eq!(got, Err(LinkError::Lost));
    }
}

#[tokio::test]
async fn what_had_arrived_is_still_read_after_the_other_side_left() {
    let (_one, _other, mut dialled, taken) = connected().await;
    let (mut sender, mut receiver) = taken.split();
    for _ in 0..10 {
        dialled.send(&confirmed()).await.unwrap();
    }
    tokio::time::sleep(Duration::from_millis(200)).await;
    drop(dialled);
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(sender.send(&confirmed()).await, Err(LinkError::Lost));
    drop(sender);
    for _ in 0..10 {
        receiver.receive().await.unwrap();
    }
    assert_eq!(receiver.receive().await, Err(LinkError::Lost));
}

/// Whichever half notices it first.
#[tokio::test]
async fn both_halves_say_why_it_ended() {
    let (one, other, dialled, _taken) = connected().await;
    let (mut sender, mut receiver) = dialled.split();
    other.unpair(&one.key());
    let got = timeout(SOON, receiver.receive()).await.unwrap();
    assert_eq!(got, Err(LinkError::Refused));
    drop(receiver);
    for _ in 0..2 {
        assert_eq!(sender.send(&confirmed()).await, Err(LinkError::Refused));
    }
}

/// Whoever dials again, at another address, may not have read yet how the last one ended.
#[tokio::test]
async fn dialling_again_does_not_hide_how_the_last_one_ended() {
    let (a, b) = (LinkSecret::generate(), LinkSecret::generate());
    let one = Link::open(&a, anywhere(), [(b.key(), anywhere())])
        .await
        .unwrap();
    let mut before = Link::open(&b, anywhere(), [(a.key(), anywhere())])
        .await
        .unwrap();
    let at = before.address();
    let (dialled, taken) = tokio::join!(dial(&one, b.key(), at), accepted(&mut before));
    let (mut dialled, mut taken) = (dialled.unwrap(), taken);
    for _ in 0..3 {
        taken.send(&confirmed()).await.unwrap();
    }
    tokio::time::sleep(Duration::from_millis(200)).await;
    before.unpair(&a.key());
    tokio::time::sleep(Duration::from_millis(200)).await;
    before.close().await;

    let mut after = Link::open(&b, anywhere(), [(a.key(), anywhere())])
        .await
        .unwrap();
    let at = after.address();
    let (again, _taken) = tokio::join!(dial(&one, b.key(), at), accepted(&mut after));
    let _again = again.unwrap();
    for _ in 0..3 {
        dialled.receive().await.unwrap();
    }
    assert_eq!(dialled.receive().await, Err(LinkError::Refused));
}

/// It would notice by itself only after 15 seconds.
#[tokio::test]
async fn a_link_that_closes_says_so() {
    let (one, _other, _dialled, mut taken) = connected().await;
    one.close().await;
    let heard = timeout(SOON, taken.receive()).await;
    assert_eq!(heard.expect("at once"), Err(LinkError::Lost));
}

/// It is not there any more, which is something else than taking nothing.
#[tokio::test]
async fn a_silent_peer_is_not_called_stuck() {
    let secret = LinkSecret::from_bytes(&[14; 32]);
    let own = LinkSecret::generate();
    let mut link = Link::open(&own, anywhere(), [(secret.key(), anywhere())])
        .await
        .unwrap();
    dies_after_connecting([14; 32], address(&link));
    let mut taken = accepted(&mut link).await;
    let sending = async {
        loop {
            let sent = taken.send(&confirmed()).await;
            if sent.is_err() {
                break sent;
            }
        }
    };
    let sent = timeout(Duration::from_secs(35), sending).await;
    assert_eq!(sent.expect("noticed"), Err(LinkError::Silent));
}

/// It takes a little every second, so that no single write waits for long.
#[tokio::test]
async fn a_machine_that_takes_almost_nothing_loses_the_connection_too() {
    let secret = LinkSecret::from_bytes(&[15; 32]);
    let own = LinkSecret::generate();
    let link = Link::open(&own, anywhere(), [(secret.key(), anywhere())])
        .await
        .unwrap();
    let room = QuicTransportConfig::builder()
        .stream_receive_window(1000_u32.into())
        .build();
    let slow = Endpoint::builder(presets::Minimal)
        .relay_mode(RelayMode::Disabled)
        .transport_config(room)
        .secret_key(SecretKey::from_bytes(&[15; 32]))
        .clear_ip_transports()
        .bind_addr(anywhere())
        .unwrap()
        .alpns(vec![ALPN.to_vec()])
        .bind()
        .await
        .unwrap();
    let at = slow.bound_sockets()[0];
    let trickle = async {
        let connection = slow.accept().await.unwrap().await.unwrap();
        let mut said = connection.open_uni().await.unwrap();
        said.write_all(b"!").await.unwrap();
        let mut heard = connection.accept_uni().await.unwrap();
        while heard.read(&mut [0; 200]).await.is_ok() {
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
        std::future::pending::<()>().await;
    };
    let machine = SigningKey::from_bytes(&[1; 32]);
    let signed = machine.sign(Draft {
        id: MessageId::random(),
        from: "api".parse().unwrap(),
        from_id: None,
        to: "web".parse().unwrap(),
        to_machine: machine.machine_key(),
        in_reply_to: None,
        sent_at_ms: 0,
        content_type: None,
        text: Text::from("x".repeat(100_000)),
        depth: 0,
        broadcast: None,
        no_hurry: false,
    });
    let message = Frame::Message {
        expires_in: Duration::from_secs(60),
        signed: Box::new(signed.into_message()),
    };
    let sending = async {
        let mut connection = dial(&link, secret.key(), at).await.unwrap();
        connection.send(&message).await
    };
    let sent = timeout(Duration::from_secs(35), async {
        tokio::select! {
            sent = sending => sent,
            () = trickle => unreachable!(),
        }
    });
    assert_eq!(sent.await.expect("noticed"), Err(LinkError::Stuck));
}

/// It lives, but never reads.
#[tokio::test]
async fn a_machine_that_takes_nothing_loses_the_connection() {
    let (_one, _other, mut dialled, mut taken) = connected().await;
    let sending = async {
        loop {
            let sent = dialled.send(&confirmed()).await;
            if sent.is_err() {
                break sent;
            }
        }
    };
    let sent = timeout(Duration::from_secs(35), sending).await;
    assert_eq!(sent.expect("noticed"), Err(LinkError::Stuck));
    let rest = timeout(SOON, async { while taken.receive().await.is_ok() {} });
    rest.await.unwrap();
}

/// Also not what had already arrived.
#[tokio::test]
async fn nothing_is_read_after_the_pairing_ended() {
    let (one, other, mut dialled, mut taken) = connected().await;
    for _ in 0..200 {
        dialled.send(&confirmed()).await.unwrap();
    }
    timeout(SOON, taken.receive()).await.unwrap().unwrap();
    tokio::time::sleep(Duration::from_millis(200)).await;
    other.unpair(&one.key());
    assert_eq!(taken.receive().await, Err(LinkError::Lost));
}

/// The first packet of a connection.
async fn beginning() -> Vec<u8> {
    let between = UdpSocket::bind(anywhere()).await.unwrap();
    let anybody = SecretKey::from_bytes(&[1; 32]).public();
    let to = EndpointAddr::new(anybody).with_ip_addr(between.local_addr().unwrap());
    let stranger = stranger([16; 32], BOTH, ALPN).await;
    let mut packet = [0; 2048];
    let size = tokio::select! {
        _ = stranger.connect(to, ALPN) => unreachable!("nobody answers it"),
        got = between.recv_from(&mut packet) => got.unwrap().0,
    };
    packet[..size].to_vec()
}

/// What a scanner could send from `ip`: how a connection begins, and the same in a version that nobody
/// speaks. Which of them get an answer.
async fn answered(link: &Link, ip: &str) -> [bool; 2] {
    let mut packet = [0; 2048];
    let beginning = beginning().await;
    let mut other_version = beginning.clone();
    other_version[1..5].copy_from_slice(&[0, 0, 0, 9]);
    let mut heard = [false; 2];
    let from = UdpSocket::bind((ip, 0)).await.unwrap();
    for (heard, probe) in heard.iter_mut().zip([beginning, other_version]) {
        from.send_to(&probe, link.address()).await.unwrap();
        let answer = timeout(Duration::from_millis(500), from.recv_from(&mut packet));
        *heard = answer.await.is_ok();
    }
    heard
}

#[tokio::test]
async fn an_unknown_address_gets_no_answer() {
    const ELSEWHERE: &str = "127.0.0.9";
    let own = LinkSecret::generate();
    let peer = LinkSecret::generate().key();
    let link = Link::open(&own, anywhere(), [(peer, anywhere())])
        .await
        .unwrap();
    let mut last = link.stranger();
    assert_eq!(*last.borrow_and_update(), None);
    assert_eq!(answered(&link, ELSEWHERE).await, [false; 2]);
    assert_eq!(*last.borrow_and_update(), Some(ELSEWHERE.parse().unwrap()));
    assert_eq!(answered(&link, "127.0.0.1").await, [true; 2], "known");
    assert!(!last.has_changed().unwrap());

    link.pair(peer, at(ELSEWHERE));
    assert_eq!(answered(&link, ELSEWHERE).await, [true; 2], "it moved");
    assert_eq!(answered(&link, "127.0.0.1").await, [false; 2], "it left");
    link.unpair(&peer);
    assert_eq!(answered(&link, ELSEWHERE).await, [false; 2], "it ended");
}

/// It could be at any of them, and an answer has to come from the address that was asked.
#[tokio::test]
async fn it_listens_on_one_address() {
    for wrong in ["0.0.0.0", "::", "::ffff:0.0.0.0", "fe80::1"] {
        let opened = Link::open(&LinkSecret::generate(), at(wrong), []).await;
        let Err(LinkError::Open { why, .. }) = opened else {
            panic!("{opened:?}")
        };
        assert!(why.contains("one address"), "{wrong}: {why}");
    }
    let (a, b) = (LinkSecret::generate(), LinkSecret::generate());
    let at = at("::1");
    let one = Link::open(&a, at, [(b.key(), at)]).await.unwrap();
    let mut other = Link::open(&b, at, [(a.key(), at)]).await.unwrap();
    let (key, at) = (other.key(), other.address());
    let (dialled, _) = tokio::join!(dial(&one, key, at), accepted(&mut other));
    dialled.unwrap();
}

/// It takes a break after 32 of them, and must not forget to go on.
#[tokio::test]
async fn it_goes_on_after_many_packets_from_strangers() {
    let (_, link) = pair().await;
    let [stranger, friend] = ["127.0.0.9", "127.0.0.1"].map(|ip| {
        let socket = std::net::UdpSocket::bind((ip, 0)).unwrap();
        socket.set_nonblocking(true).unwrap();
        socket
    });
    let mut last = link.stranger();
    let beginning = beginning().await;
    // Nothing else runs until the first `await`.
    for _ in 0..40 {
        stranger.send_to(&[0; 100], link.address()).unwrap();
    }
    friend.send_to(&beginning, link.address()).unwrap();
    timeout(SOON, last.changed()).await.unwrap().unwrap();
    let friend = UdpSocket::from_std(friend).unwrap();
    let mut packet = [0; 2048];
    let answer = timeout(SOON, friend.recv_from(&mut packet));
    answer.await.expect("an answer").unwrap();
}

/// It dials where nobody is, and the other side dials afterwards.
#[tokio::test]
async fn a_dial_that_fails_locks_nobody_out() {
    let (a, b) = (LinkSecret::generate(), LinkSecret::generate());
    let nobody = UdpSocket::bind((PAIR[1], 0)).await.unwrap();
    let nobody = nobody.local_addr().unwrap();
    let mut one = Link::open(&a, at(PAIR[0]), [(b.key(), nobody)])
        .await
        .unwrap();
    let to = one.address();
    let other = Link::open(&b, at(PAIR[1]), [(a.key(), to)]).await.unwrap();
    assert_eq!(one.connect(b.key()).await.unwrap_err(), LinkError::Silent);
    let (dialled, _) = tokio::join!(other.connect(a.key()), accepted(&mut one));
    dialled.unwrap();
}

/// Otherwise the other side would hear only silence.
#[tokio::test]
async fn a_machine_that_gets_another_address_hears_why() {
    let (one, other, _dialled, mut taken) = connected().await;
    one.pair(other.key(), other.address());
    let still = timeout(Duration::from_millis(500), taken.receive()).await;
    assert!(still.is_err(), "the same address: {still:?}");
    one.pair(other.key(), at("127.0.0.9"));
    let heard = timeout(SOON, taken.receive()).await;
    assert_eq!(heard.expect("at once"), Err(LinkError::Replaced));
}

/// iroh looks for more ways to each machine, at the addresses that the machine names.
#[tokio::test]
async fn nobody_can_make_it_send_to_an_address_that_they_name() {
    let secret = LinkSecret::from_bytes(&[17; 32]);
    let own = LinkSecret::generate();
    let mut link = Link::open(&own, anywhere(), [(secret.key(), anywhere())])
        .await
        .unwrap();
    let victim = UdpSocket::bind("127.0.0.10:0").await.unwrap();
    let friend = stranger([17; 32], BOTH, ALPN).await;
    friend.add_external_addr(victim.local_addr().unwrap()).await;
    let to = address(&link);
    let (connection, _taken) = tokio::join!(friend.connect(to, ALPN), accepted(&mut link));
    let _connection = connection.unwrap();
    let mut packet = [0; 2048];
    let heard = timeout(Duration::from_secs(4), async {
        loop {
            let (_, from) = victim.recv_from(&mut packet).await.unwrap();
            if from == link.address() {
                break;
            }
        }
    });
    assert!(heard.await.is_err(), "it sent something there");
}

/// Starts 40 connections from `ip`, and hears no answer to them. A forged address does not even get
/// the question whether it is real.
async fn flood(to: &Link, ip: &str, is_forged: bool) -> JoinSet<()> {
    let between = UdpSocket::bind((ip, 0)).await.unwrap();
    let (link, key) = (to.address(), address(to).id);
    let at = EndpointAddr::new(key).with_ip_addr(between.local_addr().unwrap());
    let stranger = stranger([13; 32], BOTH, ALPN).await;
    let its = stranger.bound_sockets()[0];
    let mut running = JoinSet::new();
    for _ in 0..40 {
        let (stranger, at) = (stranger.clone(), at.clone());
        running.spawn(async move {
            let _ = stranger.connect(at, ALPN).await;
        });
    }
    running.spawn(async move {
        let mut packet = [0; 2048];
        loop {
            let (size, from) = between.recv_from(&mut packet).await.unwrap();
            let is_question = packet[0] & 0xf0 == 0xf0;
            if from != link {
                between.send_to(&packet[..size], link).await.unwrap();
            } else if is_question && !is_forged {
                between.send_to(&packet[..size], its).await.unwrap();
            }
        }
    });
    tokio::time::sleep(Duration::from_millis(1500)).await;
    running
}

#[tokio::test]
async fn a_flood_of_strangers_keeps_nobody_out() {
    for is_forged in [true, false] {
        let (one, mut other) = pair().await;
        // Otherwise nobody would even look at what they send.
        let flooding = "127.0.0.9";
        other.pair(LinkSecret::generate().key(), at(flooding));
        let _running = flood(&other, flooding, is_forged).await;
        let (key, at) = (other.key(), other.address());
        let (dialled, taken) = tokio::join!(
            timeout(SOON, dial(&one, key, at)),
            timeout(SOON, other.accept())
        );
        assert!(matches!(dialled, Ok(Ok(_))), "{is_forged}: {dialled:?}");
        taken.unwrap().unwrap();
    }
}

/// A stranger that begins and never goes on.
#[tokio::test]
async fn others_do_not_wait_for_a_slow_one() {
    let (one, mut other) = pair().await;
    let secret = LinkSecret::from_bytes(&[5; 32]);
    other.pair(secret.key(), anywhere());
    let slow = stranger([5; 32], BOTH, ALPN).await;
    let held = slow.connect(address(&other), ALPN).await.unwrap();
    let first = accepted(&mut other).await;
    assert_eq!(first.peer(), secret.key(), "it never opened its stream");
    let (key, at) = (other.key(), other.address());
    let (dialled, _) = tokio::join!(dial(&one, key, at), accepted(&mut other));
    dialled.unwrap();
    drop(held);
}

/// As a peer sends it: the byte that opens a stream, a length, and what follows.
fn sent(length: usize, json: &[u8]) -> Vec<u8> {
    let length = u32::try_from(length).unwrap().to_be_bytes();
    [b"!", length.as_slice(), json].concat()
}

#[tokio::test]
async fn what_is_no_frame_ends_the_connection() {
    let secret = LinkSecret::from_bytes(&[4; 32]);
    let own = LinkSecret::generate();
    let mut link = Link::open(&own, anywhere(), [(secret.key(), anywhere())])
        .await
        .unwrap();
    let odd = stranger([4; 32], BOTH, ALPN).await;
    let to = address(&link);
    let good = confirmed().encode().unwrap();
    let unknown = br#"{"approve":{}}"#;
    // As from a version of bark that knows more of a message. So that one has another `ALPN`.
    let more = br#"{"message":{"text":"a","files":[]}}"#;
    // Whether its stream ends there. If not, a good frame follows, which nobody may get.
    for (bytes, ends, expected) in [
        (
            sent(2, b"{}"),
            false,
            LinkError::Frame(FrameError::WrongShape),
        ),
        (
            sent(more.len(), more),
            false,
            LinkError::Frame(FrameError::WrongShape),
        ),
        (
            sent(4, b"bark"),
            false,
            LinkError::Frame(FrameError::NotJson),
        ),
        (
            sent(unknown.len(), unknown),
            false,
            LinkError::Frame(FrameError::UnknownKind),
        ),
        (
            sent(FRAME_MAX + 1, b""),
            false,
            LinkError::Frame(FrameError::TooLong),
        ),
        (sent(100, b"{"), true, LinkError::Lost),
    ] {
        let (connection, taken) = tokio::join!(odd.connect(to.clone(), ALPN), accepted(&mut link));
        let (connection, mut taken) = (connection.unwrap(), taken);
        let mut stream = connection.open_uni().await.unwrap();
        stream.write_all(&bytes).await.unwrap();
        if ends {
            stream.finish().unwrap();
        } else {
            stream.write_all(&good).await.unwrap();
        }
        for _ in 0..2 {
            let got = timeout(SOON, taken.receive()).await.unwrap();
            assert_eq!(got, Err(expected.clone()));
        }
        timeout(SOON, connection.closed()).await.unwrap();
    }
}

/// It does not wait for an answer, as an honest machine does.
#[tokio::test]
async fn what_a_machine_that_is_not_paired_sends_reaches_nobody() {
    let (_, mut other) = pair().await;
    let stranger = stranger([7; 32], BOTH, ALPN).await;
    let frame = [b"!", confirmed().encode().unwrap().as_slice()].concat();
    let sends = async {
        // Its own side of the handshake is done before it hears that it is refused.
        let connection = stranger.connect(address(&other), ALPN).await.unwrap();
        if let Ok(mut stream) = connection.open_uni().await {
            let _ = stream.write_all(&frame).await;
        }
        connection.closed().await
    };
    let closed = timeout(SOON, sends).await.expect("it is turned away");
    assert!(
        matches!(
            closed,
            ConnectionError::ApplicationClosed(_) | ConnectionError::ConnectionClosed(_)
        ),
        "{closed:?}"
    );
    let taken = timeout(Duration::from_millis(500), other.accept()).await;
    assert!(taken.is_err(), "nobody is told about it");
}

/// It takes 15 to 20 seconds: iroh counts from the first thing it sent after it heard nothing more.
#[tokio::test]
async fn a_peer_that_falls_silent_is_noticed() {
    let secret = LinkSecret::from_bytes(&[3; 32]);
    let own = LinkSecret::generate();
    let mut link = Link::open(&own, anywhere(), [(secret.key(), anywhere())])
        .await
        .unwrap();
    let to = address(&link);
    dies_after_connecting([3; 32], to);
    let mut taken = accepted(&mut link).await;
    let since = Instant::now();
    let got = timeout(Duration::from_secs(25), taken.receive()).await;
    assert_eq!(got.expect("noticed"), Err(LinkError::Silent));
    let after = since.elapsed();
    assert!(after > Duration::from_secs(14), "{after:?}");
    assert!(after < Duration::from_secs(23), "{after:?}");
}

/// Two paired links that reach each other only through a network that the test controls.
async fn apart() -> (Link, Link, Network) {
    let (a, b) = (LinkSecret::generate(), LinkSecret::generate());
    let one = Link::open(&a, at(PAIR[0]), []).await.unwrap();
    let other = Link::open(&b, at(PAIR[1]), []).await.unwrap();
    let network = Network::between(one.address(), other.address());
    one.pair(b.key(), network.to_other.at());
    other.pair(a.key(), network.to_one.at());
    (one, other, network)
}

#[tokio::test]
async fn a_bad_network_loses_no_frame_and_changes_no_order() {
    let (one, mut other, network) = apart().await;
    network.set(Weather {
        lost: 0.1,
        late: Duration::from_millis(5),
        mixed: Duration::from_millis(10),
        ..Weather::GOOD
    });
    let (dialled, taken) = tokio::join!(one.connect(other.key()), accepted(&mut other));
    let (mut dialled, mut taken) = (dialled.unwrap(), taken);
    let frames: Vec<_> = (0..3000).map(|_| confirmed()).collect();
    let before = network.to_other.lost();
    let sending = async {
        for frame in &frames {
            dialled.send(frame).await.unwrap();
        }
    };
    let receiving = async {
        for frame in &frames {
            assert_eq!(&taken.receive().await.unwrap(), frame);
        }
    };
    let both = async { tokio::join!(sending, receiving) };
    timeout(LONG, both).await.unwrap();
    let lost = network.to_other.lost() - before;
    assert!(lost > 5, "the network was too good: {lost}");
}

/// Shorter than a machine may say nothing.
#[tokio::test]
async fn a_short_silence_ends_nothing() {
    let (one, mut other, network) = apart().await;
    let (dialled, taken) = tokio::join!(one.connect(other.key()), accepted(&mut other));
    let (mut dialled, mut taken) = (dialled.unwrap(), taken);
    network.set(Weather::SILENT);
    let frame = confirmed();
    dialled.send(&frame).await.unwrap();
    let early = timeout(Duration::from_secs(8), taken.receive()).await;
    assert!(early.is_err(), "{early:?}");
    network.set(Weather::GOOD);
    let got = timeout(LONG, taken.receive()).await;
    assert_eq!(got.expect("sent again"), Ok(frame));
}

/// Only one way is broken, but neither side may believe in the connection.
#[tokio::test]
async fn both_notice_a_silence_in_one_direction_and_connect_again_after_it() {
    let (one, mut other, network) = apart().await;
    let (dialled, taken) = tokio::join!(one.connect(other.key()), accepted(&mut other));
    let (mut dialled, mut taken) = (dialled.unwrap(), taken);
    network.to_one.set(Weather::SILENT);
    let (here, there) = timeout(Duration::from_secs(45), async {
        tokio::join!(dialled.receive(), taken.receive())
    })
    .await
    .expect("noticed");
    assert_eq!(here, Err(LinkError::Silent));
    assert!(there.is_err(), "{there:?}");
    network.set(Weather::GOOD);
    let (again, _) = tokio::join!(one.connect(other.key()), accepted(&mut other));
    again.unwrap();
}

const PAIR: [&str; 2] = ["127.0.0.2", "127.0.0.3"];

/// What the next test watches from outside.
#[tokio::test]
#[ignore = "runs inside `it_sends_nothing_to_anybody_else`"]
async fn a_pair_that_talks() {
    let (a, b) = (LinkSecret::generate(), LinkSecret::generate());
    let at = PAIR.map(at);
    let one = Link::open(&a, at[0], [(b.key(), at[1])]).await.unwrap();
    let mut other = Link::open(&b, at[1], [(a.key(), at[0])]).await.unwrap();
    let (key, at) = (other.key(), other.address());
    let (dialled, taken) = tokio::join!(dial(&one, key, at), accepted(&mut other));
    let (mut dialled, mut taken) = (dialled.unwrap(), taken);
    // Long enough for iroh to look for other ways to its peer.
    for _ in 0..6 {
        dialled.send(&confirmed()).await.unwrap();
        taken.receive().await.unwrap();
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
}

#[test]
#[cfg_attr(not(target_os = "linux"), ignore = "it needs strace")]
fn it_sends_nothing_to_anybody_else() {
    let mut strace = Command::new("strace");
    strace.args(["-f", "-qq", "-e", "trace=connect,sendto,sendmsg,sendmmsg"]);
    strace.arg(std::env::current_exe().unwrap());
    strace.args(["--exact", "a_pair_that_talks", "--ignored"]);
    let ran = strace.output().expect("strace is installed");
    assert!(ran.status.success(), "{ran:?}");
    let trace = String::from_utf8(ran.stderr).unwrap();
    let mut seen = 0;
    for line in trace.lines() {
        // A library asks for the local address like this. It sends nothing.
        if line.contains(" connect(") && line.contains("10.254.254.254") {
            continue;
        }
        for part in line.split("sin").skip(1) {
            let Some(ip) = part.split('"').nth(1).filter(|_| part.contains("addr")) else {
                continue;
            };
            assert!(PAIR.contains(&ip), "{line}");
            seen += 1;
        }
    }
    assert!(seen > 10, "{trace}");
}

/// The rest of the frame never comes, so the next one would be read as a part of it.
#[tokio::test]
async fn after_a_frame_that_was_cut_short_nothing_is_sent() {
    let (_one, _other, mut dialled, mut taken) = connected().await;
    // The other side does not read, so at some point there is no more room.
    let filled = timeout(Duration::from_secs(1), async {
        loop {
            dialled.send(&confirmed()).await.unwrap();
        }
    });
    assert!(filled.await.is_err());
    assert_eq!(dialled.send(&confirmed()).await, Err(LinkError::Lost));
    let rest = timeout(SOON, async { while taken.receive().await.is_ok() {} });
    rest.await.unwrap();
}

#[test]
fn a_secret_is_not_shown() {
    let secret = LinkSecret::from_bytes(&[7; 32]);
    assert_eq!(format!("{secret:?}"), "LinkSecret(SigningKey(hidden))");
    assert_eq!(*secret.to_bytes(), [7; 32]);
    let key = secret.key();
    assert_eq!(key.to_string().parse(), Ok(key));
    assert_eq!(format!("{key:?}"), format!("LinkKey({key})"));
}
