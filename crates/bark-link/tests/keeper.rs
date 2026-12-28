//! Two real keepers, that find each other without anybody telling them to.

use std::net::{SocketAddr, UdpSocket};
use std::time::{Duration, Instant};

use bark_link::{Connection, Event, Keeper, LinkError, LinkKey, LinkSecret};
use bark_proto::{Frame, MessageId};
use bark_testkit::network::{Network, Weather};
use bark_testkit::wait::{DEADLINE, LONG};
use iroh::endpoint::presets;
use iroh::{Endpoint, RelayMode, SecretKey};
use tokio::sync::mpsc;
use tokio::task::JoinSet;
use tokio::time::{sleep, timeout};

/// For what will come.
const SOON: Duration = DEADLINE;
/// Nothing more happens after this long, unless something waits.
const QUIET: Duration = Duration::from_millis(300);

fn anywhere(ip: &str) -> SocketAddr {
    SocketAddr::new(ip.parse().unwrap(), 0)
}

fn confirmed() -> Frame {
    let id = MessageId::random();
    Frame::Confirmed { id }
}

/// Two machines with a network between them. They are not paired yet.
struct Two {
    secrets: [LinkSecret; 2],
    one: Keeper,
    other: Keeper,
    network: Network,
}

impl Two {
    async fn new() -> Self {
        let secrets = [LinkSecret::generate(), LinkSecret::generate()];
        let one = Keeper::open(&secrets[0], anywhere("127.0.0.2"), []);
        let other = Keeper::open(&secrets[1], anywhere("127.0.0.3"), []);
        let (one, other) = (one.await.unwrap(), other.await.unwrap());
        let network = Network::between(one.address(), other.address());
        Self {
            secrets,
            one,
            other,
            network,
        }
    }

    fn pair(&self) {
        self.one.pair(self.other.key(), self.network.to_other.at());
        self.other.pair(self.one.key(), self.network.to_one.at());
    }

    async fn paired() -> (Self, Connection, Connection) {
        let mut two = Self::new().await;
        two.pair();
        let (one, other) = two.settle().await;
        (two, one, other)
    }

    /// What each has once nothing more happens. Fails if that does not work both ways.
    async fn settle(&mut self) -> (Connection, Connection) {
        let mut held = [None, None];
        let settled = async {
            loop {
                let (side, event) = tokio::select! {
                    event = self.one.next() => (0, event),
                    event = self.other.next() => (1, event),
                    () = sleep(QUIET), if held.iter().all(Option::is_some) => break,
                };
                match event.expect("it is open") {
                    Event::Connected(connection) => held[side] = Some(connection),
                    Event::Apart { why, .. } => println!("{side}: {why}"),
                    Event::Asked(giving) => panic!("nobody fetches files: {giving:?}"),
                }
            }
        };
        let settled = timeout(LONG, settled).await;
        settled.expect("they find each other");
        let [Some(mut one), Some(mut other)] = held else {
            unreachable!("both are there");
        };
        for _ in 0..3 {
            let (here, there) = (confirmed(), confirmed());
            one.send(&here).await.unwrap();
            other.send(&there).await.unwrap();
            let got = timeout(SOON, async { tokio::join!(one.receive(), other.receive()) });
            assert_eq!(got.await.unwrap(), (Ok(there), Ok(here)));
        }
        (one, other)
    }
}

/// Made with iroh itself.
async fn stranger(secret: SecretKey, alpn: &[u8]) -> Endpoint {
    let endpoint = Endpoint::builder(presets::Minimal)
        .relay_mode(RelayMode::Disabled)
        .secret_key(secret)
        .alpns(vec![alpn.to_vec()])
        .bind_addr("127.0.0.3:0")
        .unwrap();
    endpoint.bind().await.unwrap()
}

fn connection(event: Option<Event>) -> Connection {
    match event {
        Some(Event::Connected(connection)) => connection,
        other => panic!("{other:?}"),
    }
}

/// Why it has ended.
async fn ended(connection: &mut Connection) -> LinkError {
    let received = timeout(SOON, connection.receive()).await;
    received.expect("in time").expect_err("it has ended")
}

async fn apart(keeper: &mut Keeper) -> LinkError {
    match timeout(SOON, keeper.next()).await.expect("in time") {
        Some(Event::Apart { why, .. }) => why,
        other => panic!("{other:?}"),
    }
}

/// Both dial at the same moment, so many of these cross.
#[tokio::test]
async fn two_that_dial_each_other_keep_the_same_connection() {
    for _ in 0..8 {
        let (mut two, one, other) = Two::paired().await;
        assert_eq!((one.peer(), other.peer()), (two.other.key(), two.one.key()));
        let nothing = async { tokio::join!(two.one.next(), two.other.next()) };
        assert!(timeout(QUIET, nothing).await.is_err(), "it stays");
    }
}

#[tokio::test]
async fn it_knows_whether_there_is_a_connection() {
    let mut two = Two::new().await;
    let (one, other) = (two.one.key(), two.other.key());
    assert!(!two.one.is_connected(&other), "not paired");
    two.one.pair(other, two.network.to_other.at());
    assert!(!two.one.is_connected(&other), "not yet");
    two.pair();
    let (_one, _other) = two.settle().await;
    assert!(two.one.is_connected(&other) && two.other.is_connected(&one));
    two.one.unpair(&other);
    assert!(!two.one.is_connected(&other), "it was ended here");
    let noticed = async {
        while two.other.is_connected(&one) {
            sleep(Duration::from_millis(10)).await;
        }
    };
    timeout(SOON, noticed).await.expect("it was ended there");
}

/// Whoever drops it, and also if nobody asks why it ended.
#[tokio::test]
async fn they_connect_again_after_a_connection_ended() {
    let (mut two, one, other) = Two::paired().await;
    drop(one);
    let (one, _other) = two.settle().await;
    drop(other);
    let since = Instant::now();
    drop((one, _other));
    two.settle().await;
    assert!(since.elapsed() < SOON, "{:?}", since.elapsed());
}

/// The other side trusts the dead connection for up to 20 seconds. A new one has to get in before.
#[tokio::test]
async fn a_machine_that_restarted_is_connected_again_at_once() {
    let (mut two, one, mut old) = Two::paired().await;
    // After this long, no two dials can have crossed.
    let idle = async { tokio::join!(two.one.next(), two.other.next()) };
    assert!(timeout(Duration::from_secs(10), idle).await.is_err());
    // It dies without a word.
    two.network.set(Weather::SILENT);
    let at = two.one.address();
    let peer = (two.other.key(), two.network.to_other.at());
    let elsewhere = Keeper::open(&two.secrets[0], anywhere("127.0.0.2"), []);
    two.one = elsewhere.await.unwrap();
    drop(one);
    two.one = reopened(&two.secrets[0], at, peer).await;
    two.network.set(Weather::GOOD);
    let since = Instant::now();
    two.settle().await;
    assert!(since.elapsed() < SOON, "{:?}", since.elapsed());
    // It had not noticed that the old one was silent. It closed it itself.
    assert_eq!(ended(&mut old).await, LinkError::Lost);
}

/// The one before has to leave the address first.
async fn reopened(secret: &LinkSecret, at: SocketAddr, peer: (LinkKey, SocketAddr)) -> Keeper {
    let opened = async {
        loop {
            match Keeper::open(secret, at, [peer]).await {
                Ok(keeper) => return keeper,
                Err(_) => sleep(Duration::from_millis(10)).await,
            }
        }
    };
    timeout(SOON, opened).await.expect("the address is free")
}

#[tokio::test]
async fn a_keeper_that_closes_says_so() {
    let (two, _one, mut other) = Two::paired().await;
    two.one.close().await;
    // Silence would take 15 seconds.
    assert_ne!(ended(&mut other).await, LinkError::Silent);
}

/// The first one waited until somebody asked, and was replaced meanwhile.
#[tokio::test]
async fn it_hands_out_only_the_connection_of_now() {
    let mut two = Two::new().await;
    two.pair();
    let mut dialled = Vec::new();
    for _ in 0..2 {
        two.other.start_over();
        let event = timeout(SOON, two.other.next()).await.unwrap();
        dialled.push(connection(event));
    }
    let mut taken = connection(timeout(SOON, two.one.next()).await.unwrap());
    let frame = confirmed();
    dialled[1].send(&frame).await.unwrap();
    assert_eq!(timeout(SOON, taken.receive()).await.unwrap(), Ok(frame));
}

/// Its dial has long succeeded when somebody asks, and the other machine has dialled again since. To take
/// that for two dials that crossed would keep the dead connection and close the good one.
#[tokio::test]
async fn it_does_not_go_back_to_a_dial_that_nobody_asked_about() {
    let two = Two::new().await;
    two.pair();
    let (mut small, mut large) = (two.one, two.other);
    if large.key().as_bytes() < small.key().as_bytes() {
        (small, large) = (large, small);
    }
    // Asked once, it only begins to dial.
    tokio::select! {
        biased;
        event = small.next() => panic!("{event:?}"),
        () = std::future::ready(()) => {}
    }
    sleep(QUIET).await;
    large.start_over();
    let mut dialled = connection(timeout(SOON, large.next()).await.unwrap());
    let mut taken = connection(timeout(SOON, small.next()).await.unwrap());
    assert!(timeout(QUIET, small.next()).await.is_err(), "nothing else");
    let frame = confirmed();
    dialled.send(&frame).await.unwrap();
    assert_eq!(timeout(SOON, taken.receive()).await.unwrap(), Ok(frame));
}

/// As after sleep: the connection is dead, and neither side knows.
#[tokio::test]
async fn it_starts_over_when_it_is_told_to() {
    let (mut two, mut one, mut other) = Two::paired().await;
    let since = Instant::now();
    two.one.start_over();
    two.settle().await;
    assert!(since.elapsed() < SOON, "{:?}", since.elapsed());
    ended(&mut one).await;
    ended(&mut other).await;
}

#[tokio::test]
async fn it_dials_only_as_long_as_they_are_paired() {
    let mut two = Two::new().await;
    let nothing = async { tokio::join!(two.one.next(), two.other.next()) };
    assert!(timeout(QUIET, nothing).await.is_err(), "nobody is paired");
    two.pair();
    let (mut one, mut other) = two.settle().await;
    let (key, back) = (two.other.key(), two.one.key());
    two.one.unpair(&key);
    two.other.unpair(&back);
    ended(&mut one).await;
    ended(&mut other).await;
    let nothing = async { tokio::join!(two.one.next(), two.other.next()) };
    assert!(timeout(4 * QUIET, nothing).await.is_err());
    two.pair();
    two.settle().await;
}

/// The other machine cannot talk to it, and says so at once. Only a nudge makes it ask again soon.
#[tokio::test]
async fn it_says_why_there_is_no_connection_and_dials_again_when_nudged() {
    let secret = SecretKey::from_bytes(&[7; 32]);
    let key: LinkKey = secret.public().to_string().parse().unwrap();
    let newer = stranger(secret, b"bark/6").await;
    let at = newer.bound_sockets()[0];
    let answers = tokio::spawn(async move {
        while let Some(incoming) = newer.accept().await {
            let _ = incoming.await;
        }
    });
    let secret = LinkSecret::generate();
    let mut keeper = Keeper::open(&secret, anywhere("127.0.0.2"), [(key, at)])
        .await
        .unwrap();
    assert_eq!(apart(&mut keeper).await, LinkError::OtherProtocol);
    let again = timeout(Duration::from_secs(2), keeper.next()).await;
    assert!(again.is_err(), "{again:?}");
    keeper.nudge(key);
    assert_eq!(apart(&mut keeper).await, LinkError::OtherProtocol);
    answers.abort();
}

/// It dials the old address, where nobody answers, when it gets the new one.
#[tokio::test]
async fn a_new_address_is_dialled_at_once() {
    let nobody = UdpSocket::bind("127.0.0.9:0").unwrap();
    let secrets = [LinkSecret::generate(), LinkSecret::generate()];
    let peer = (secrets[1].key(), nobody.local_addr().unwrap());
    let one = Keeper::open(&secrets[0], anywhere("127.0.0.2"), [peer]);
    let mut one = one.await.unwrap();
    // This one does not dial by itself: nobody asks it.
    let back = (one.key(), one.address());
    let other = Keeper::open(&secrets[1], anywhere("127.0.0.3"), [back]);
    let other = other.await.unwrap();
    assert!(timeout(QUIET, one.next()).await.is_err(), "it dials");
    one.pair(other.key(), other.address());
    connection(timeout(SOON, one.next()).await.expect("in time"));
}

/// A result of the first pairing would be taken for one of the second, and a third dial would begin.
#[tokio::test]
async fn a_dial_from_before_the_pairing_ended_does_not_count() {
    let secret = SecretKey::from_bytes(&[9; 32]);
    let key: LinkKey = secret.public().to_string().parse().unwrap();
    let machine = stranger(secret, bark_proto::ALPN).await;
    let at = machine.bound_sockets()[0];
    let (dialled, mut dials) = mpsc::unbounded_channel();
    // It lets nobody in, and does not say so.
    tokio::spawn(async move {
        while let Some(incoming) = machine.accept().await {
            let _ = dialled.send(incoming.await.unwrap());
        }
    });
    let secret = LinkSecret::generate();
    let keeper = Keeper::open(&secret, anywhere("127.0.0.2"), [(key, at)]);
    let mut keeper = keeper.await.unwrap();
    let mut open = Vec::new();
    for _ in 0..2 {
        // Not after a fixed time: the first dial of a process may wait for a slow disk.
        let dial = tokio::select! {
            dial = timeout(SOON, dials.recv()) => dial.expect("it dialled"),
            event = keeper.next() => panic!("{event:?}"),
        };
        open.push(dial.unwrap());
        keeper.unpair(&key);
        keeper.pair(key, at);
    }
    let event = timeout(Duration::from_secs(3), keeper.next()).await;
    assert!(event.is_err(), "{event:?}");
    open.push(dials.try_recv().expect("it dialled for the last pairing"));
    assert!(dials.try_recv().is_err(), "but only once");
}

/// Else it could get through after the new one, and the other machine would keep it instead.
#[tokio::test]
async fn a_dial_that_it_gave_up_on_ends() {
    let secret = SecretKey::from_bytes(&[10; 32]);
    let key: LinkKey = secret.public().to_string().parse().unwrap();
    let machine = stranger(secret, bark_proto::ALPN).await;
    let at = machine.bound_sockets()[0];
    let secret = LinkSecret::generate();
    let keeper = Keeper::open(&secret, anywhere("127.0.0.2"), [(key, at)]);
    let mut keeper = keeper.await.unwrap();
    // It is not let in, so its dial goes on.
    let dialled = async { machine.accept().await.unwrap().await.unwrap() };
    let first = tokio::select! {
        dialled = timeout(SOON, dialled) => dialled.expect("in time"),
        event = keeper.next() => panic!("{event:?}"),
    };
    keeper.start_over();
    let ended = timeout(SOON, first.closed()).await;
    assert!(ended.is_ok(), "it goes on");
}

/// The first dial ends without anything to tell, because the pairing has ended.
#[tokio::test]
async fn a_dial_that_tells_nothing_does_not_hide_the_next_one() {
    let mut paired = Vec::new();
    for (number, closes_after) in [(7, None), (8, Some(2 * QUIET))] {
        let secret = SecretKey::from_bytes(&[number; 32]);
        let key: LinkKey = secret.public().to_string().parse().unwrap();
        let machine = stranger(secret, bark_proto::ALPN).await;
        paired.push((key, machine.bound_sockets()[0]));
        // It never says that this side is let in.
        tokio::spawn(async move {
            let connection = machine.accept().await.unwrap().await.unwrap();
            match closes_after {
                Some(time) => sleep(time).await,
                None => std::future::pending().await,
            }
            connection.close(0_u32.into(), b"");
            machine.close().await;
        });
    }
    let secret = LinkSecret::generate();
    let keeper = Keeper::open(&secret, anywhere("127.0.0.2"), paired.clone());
    let mut keeper = keeper.await.unwrap();
    assert!(timeout(QUIET, keeper.next()).await.is_err());
    keeper.unpair(&paired[0].0);
    match timeout(SOON, keeper.next()).await.expect("in time") {
        Some(Event::Apart { peer, .. }) => assert_eq!(peer, paired[1].0),
        other => panic!("{other:?}"),
    }
}

/// Else two machines that lost each other could dial at the same moment again and again.
#[tokio::test]
async fn it_does_not_always_wait_equally_long() {
    let secret = SecretKey::from_bytes(&[8; 32]);
    let key: LinkKey = secret.public().to_string().parse().unwrap();
    let closes = stranger(secret, bark_proto::ALPN).await;
    let at = closes.bound_sockets()[0];
    tokio::spawn(async move {
        while let Some(incoming) = closes.accept().await {
            if let Ok(connection) = incoming.await {
                connection.close(0_u32.into(), b"");
            }
        }
    });
    let mut waits = JoinSet::new();
    for _ in 0..8 {
        waits.spawn(async move {
            let secret = LinkSecret::generate();
            let keeper = Keeper::open(&secret, anywhere("127.0.0.2"), [(key, at)]);
            let mut keeper = keeper.await.unwrap();
            apart(&mut keeper).await;
            let since = Instant::now();
            apart(&mut keeper).await;
            since.elapsed().as_millis()
        });
    }
    let waits = waits.join_all().await;
    let (least, most) = (waits.iter().min().unwrap(), waits.iter().max().unwrap());
    // How long a wait may be is a test of the upkeep, without a clock. Here it shows only that the keeper
    // lets chance in, and that no dial comes at once. No exact numbers: a busy computer notices the first
    // dial late, and the wait then looks shorter than it was.
    assert!(*least >= 250, "{waits:?}");
    assert!(most - least > 50, "{waits:?}");
}
