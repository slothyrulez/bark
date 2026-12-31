//! The connection for files, beside the link: between two real keepers, and with a hostile machine.

use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use bark_link::{
    Connection, Event, Fetching, Giving, Keeper, LinkError, LinkSecret, No, PIECE_MAX, Run,
};
use bark_proto::{ALPN, Frame, MessageId};
use bark_testkit::network::{Network, Weather};
use bark_testkit::wait::DEADLINE;
use iroh::endpoint::{self, RecvStream, SendStream, presets};
use iroh::{Endpoint, EndpointAddr, RelayMode, SecretKey};
use tokio::task::JoinSet;
use tokio::time::{sleep, timeout};

const FILES: &[u8] = b"bark-files/1";
const SOON: Duration = DEADLINE;
/// So much a hostile machine says that it has.
const ROOM: u32 = 64 * 1024 * 1024;
/// Nothing more happens after this long.
const QUIET: Duration = Duration::from_millis(300);
/// Five waits after failures, each twice as long as the one before, take at least 15 seconds.
const NO_WAITS: Duration = Duration::from_secs(8);

fn anywhere(ip: &str) -> SocketAddr {
    SocketAddr::new(ip.parse().unwrap(), 0)
}

fn run(file: u32, first: u32, pieces: u32) -> Run {
    Run {
        file,
        first,
        pieces,
    }
}

/// What a keeper says next that has to do with files. Its connections stay open.
async fn asked(keeper: &mut Keeper, links: &mut Vec<Connection>) -> Giving {
    let giving = async {
        loop {
            match keeper.next().await.expect("it is open") {
                Event::Asked(giving) => break giving,
                Event::Connected(connection) => links.push(connection),
                Event::Apart { why, .. } => println!("{why}"),
            }
        }
    };
    timeout(SOON, giving).await.expect("somebody asks")
}

/// Lets it work for a moment.
async fn rest(keeper: &mut Keeper, links: &mut Vec<Connection>) {
    let working = async {
        loop {
            match keeper.next().await.expect("it is open") {
                Event::Connected(connection) => links.push(connection),
                Event::Apart { why, .. } => println!("{why}"),
                Event::Asked(giving) => panic!("{giving:?}"),
            }
        }
    };
    let _ = timeout(QUIET, working).await;
}

/// Two paired machines with a link.
struct Two {
    one: Keeper,
    other: Keeper,
    links: [Vec<Connection>; 2],
}

impl Two {
    async fn new() -> Self {
        let (one, other) = Self::strangers().await;
        one.pair(other.key(), other.address());
        other.pair(one.key(), one.address());
        Self::linked(one, other).await
    }

    /// With a network between them that can be made worse.
    async fn apart() -> (Self, Network) {
        let (one, other) = Self::strangers().await;
        let network = Network::between(one.address(), other.address());
        one.pair(other.key(), network.to_other.at());
        other.pair(one.key(), network.to_one.at());
        (Self::linked(one, other).await, network)
    }

    async fn strangers() -> (Keeper, Keeper) {
        let secrets = [LinkSecret::generate(), LinkSecret::generate()];
        let one = Keeper::open(&secrets[0], anywhere("127.0.0.2"), []).await;
        let other = Keeper::open(&secrets[1], anywhere("127.0.0.3"), []).await;
        (one.unwrap(), other.unwrap())
    }

    async fn linked(one: Keeper, other: Keeper) -> Self {
        let links = [Vec::new(), Vec::new()];
        let mut two = Self { one, other, links };
        let linked = async {
            while !two.one.is_connected(&two.other.key()) || !two.other.is_connected(&two.one.key())
            {
                two.rest().await;
            }
            two.rest().await;
        };
        timeout(SOON, linked).await.expect("they find each other");
        two
    }

    async fn rest(&mut self) {
        let [one, other] = &mut self.links;
        tokio::join!(rest(&mut self.one, one), rest(&mut self.other, other));
    }

    /// The first one fetches from the other.
    async fn fetch(&mut self) -> (Fetching, Giving) {
        let message = MessageId::random();
        let fetching = self.one.fetch(self.other.key(), message);
        let [_, other] = &mut self.links;
        let giving = asked(&mut self.other, other);
        let (fetching, giving) = soon(async { tokio::join!(fetching, giving) }).await;
        let fetching = fetching.expect("it is let in");
        assert_eq!(giving.message(), message);
        assert_eq!(giving.peer(), self.one.key());
        (fetching, giving)
    }

    /// Says something over the newest link, both ways.
    async fn talk(&mut self) {
        let id = MessageId::random();
        let said = Frame::Confirmed { id };
        let [one, other] = &mut self.links;
        let (one, other) = (one.last_mut().unwrap(), other.last_mut().unwrap());
        for frame in [one.send(&said).await, other.send(&said).await] {
            frame.unwrap();
        }
        let got = soon(async { tokio::join!(one.receive(), other.receive()) }).await;
        assert_eq!(got, (Ok(said.clone()), Ok(said)));
    }
}

async fn soon<T>(what: impl Future<Output = T>) -> T {
    timeout(SOON, what).await.expect("in time")
}

#[tokio::test]
async fn questions_and_pieces_arrive_in_their_order() {
    let mut two = Two::new().await;
    let (mut fetching, mut giving) = two.fetch().await;
    let runs: Vec<_> = (0..16).map(|it| run(it, it * 7, 2)).collect();
    for run in &runs {
        soon(fetching.ask(*run)).await.unwrap();
    }
    let size = |file: u32, piece: u32| 1 + (file * 1000 + piece) as usize;
    let give = async {
        for expected in &runs {
            let run = giving.asked().await.unwrap().unwrap();
            assert_eq!(run, *expected);
            if run.file == 0 {
                giving.not_yet().await.unwrap();
            }
            for piece in run.first..run.first + run.pieces {
                let bytes = vec![piece as u8; size(run.file, piece)];
                giving.give(&bytes).await.unwrap();
            }
        }
        assert_eq!(giving.asked().await, Ok(None), "the other side is done");
    };
    let fetch = async {
        for run in &runs {
            for piece in run.first..run.first + run.pieces {
                let length = size(run.file, piece);
                let bytes = fetching.piece(length).await.unwrap().unwrap();
                assert_eq!(bytes, vec![piece as u8; length]);
            }
        }
        fetching.done();
    };
    soon(async { tokio::join!(give, fetch) }).await;
}

/// Two hashes for each fork in the tree above groups of 16 KiB: all forks in the piece, and those from there up to the root.
#[test]
fn a_piece_has_room_for_the_hashes_of_the_largest_file() {
    const PART: usize = 1024 * 1024;
    let in_it = PART / (16 * 1024) - 1;
    let above = u64::BITS - PART.ilog2();
    let hashes = (in_it + above as usize) * 2 * 32;
    assert!(PIECE_MAX >= PART + hashes, "{hashes}");
}

#[tokio::test]
async fn the_largest_piece_arrives() {
    let mut two = Two::new().await;
    let (mut fetching, mut giving) = two.fetch().await;
    soon(fetching.ask(run(0, 0, 1))).await.unwrap();
    let bytes: Vec<u8> = (0..PIECE_MAX).map(|it| (it % 251) as u8).collect();
    let give = async {
        giving.asked().await.unwrap();
        giving.give(&bytes).await.unwrap();
    };
    let (got, ()) = soon(async { tokio::join!(fetching.piece(PIECE_MAX), give) }).await;
    assert!(got.unwrap().unwrap() == bytes);
}

#[tokio::test]
async fn a_no_arrives_with_its_reason() {
    for no in [No::NotForYou, No::Changed, No::Over] {
        let mut two = Two::new().await;
        let (mut fetching, giving) = two.fetch().await;
        soon(fetching.ask(run(0, 0, 1))).await.unwrap();
        let hears = async move { fetching.piece(10).await };
        let (got, ()) = soon(async { tokio::join!(hears, giving.no(no)) }).await;
        assert_eq!(got, Ok(Err(no)));
    }
}

/// The next message has nothing to do with it.
#[tokio::test]
async fn after_a_no_the_next_one_is_fetched_at_once() {
    let mut two = Two::new().await;
    let begun = Instant::now();
    for _ in 0..6 {
        let (mut fetching, giving) = two.fetch().await;
        let hears = async move { fetching.piece(10).await };
        let (got, ()) = soon(async { tokio::join!(hears, giving.no(No::Over)) }).await;
        assert_eq!(got, Ok(Err(No::Over)));
    }
    let took = begun.elapsed();
    assert!(took < NO_WAITS, "at once: {took:?}");
}

/// Also if nothing is ever asked.
#[tokio::test]
async fn one_that_hears_only_no_does_not_shut_out_the_other() {
    let two = Two::new().await;
    let Two {
        one,
        other,
        links: _links,
    } = two;
    let fetches: Vec<_> = (0..1000)
        .map(|_| one.fetch(other.key(), MessageId::random()))
        .collect();
    let asks = async {
        for fetch in fetches {
            let mut fetching = fetch.await.unwrap();
            assert_eq!(fetching.piece(1).await, Ok(Err(No::Over)));
        }
    };
    let back = other.fetch(one.key(), MessageId::random());
    let refuse = |mut keeper: Keeper| async move {
        let mut links = Vec::new();
        loop {
            match keeper.next().await {
                Some(Event::Connected(connection)) => links.push(connection),
                Some(Event::Asked(giving)) => drop(tokio::spawn(giving.no(No::Over))),
                other => panic!("{other:?}"),
            }
        }
    };
    tokio::select! {
        fetching = soon(back) => assert!(fetching.is_ok()),
        () = asks => panic!("all were fetched before"),
        _ = async { tokio::join!(refuse(one), refuse(other)) } => {}
    }
}

/// The line is so slow that a piece needs longer than anybody may say nothing. But all the time something
/// comes.
#[tokio::test]
#[ignore = "it takes 80 seconds"]
async fn a_slow_line_only_takes_longer() {
    let (mut two, network) = Two::apart().await;
    let (mut fetching, mut giving) = two.fetch().await;
    network.set(Weather {
        bytes_a_second: Some(14_000),
        ..Weather::GOOD
    });
    fetching.ask(run(0, 0, 1)).await.unwrap();
    let give = async {
        assert_eq!(giving.asked().await, Ok(Some(run(0, 0, 1))));
        giving.give(&vec![7; PIECE_MAX]).await.unwrap();
        giving.asked().await
    };
    let begun = Instant::now();
    let fetch = async {
        let got = fetching.piece(PIECE_MAX).await;
        assert!(got.unwrap().unwrap() == vec![7; PIECE_MAX]);
        fetching.done();
    };
    let ((), end) = tokio::join!(fetch, give);
    assert_eq!(end, Ok(None));
    assert!(begun.elapsed() > Duration::from_secs(65), "it was slow");
    two.talk().await;
}

/// It has to wait behind the piece.
#[tokio::test]
#[ignore = "it takes 80 seconds"]
async fn a_no_behind_a_piece_arrives_on_a_slow_line() {
    let (mut two, network) = Two::apart().await;
    let (mut fetching, mut giving) = two.fetch().await;
    network.set(Weather {
        bytes_a_second: Some(14_000),
        // The end of what is said may be there before the rest of it.
        mixed: Duration::from_millis(300),
        ..Weather::GOOD
    });
    fetching.ask(run(0, 0, 2)).await.unwrap();
    let give = async {
        giving.asked().await.unwrap();
        giving.give(&vec![7; PIECE_MAX]).await.unwrap();
        giving.no(No::Changed).await;
    };
    let begun = Instant::now();
    let fetch = async {
        let got = fetching.piece(PIECE_MAX).await;
        assert!(got == Ok(Ok(vec![7; PIECE_MAX])), "the piece arrives");
        assert_eq!(fetching.piece(PIECE_MAX).await, Ok(Err(No::Changed)));
        drop(fetching);
    };
    tokio::join!(fetch, give);
    assert!(begun.elapsed() > Duration::from_secs(65), "it was slow");
}

/// It does not even try.
#[tokio::test]
async fn without_a_link_nothing_is_fetched() {
    let secrets = [LinkSecret::generate(), LinkSecret::generate()];
    let one = Keeper::open(&secrets[0], anywhere("127.0.0.2"), []).await;
    let one = one.unwrap();
    let nobody = std::net::UdpSocket::bind("127.0.0.3:0").unwrap();
    nobody.set_nonblocking(true).unwrap();
    let (peer, message) = (secrets[1].key(), MessageId::random());
    let refused = soon(one.fetch(peer, message)).await;
    assert_eq!(refused.unwrap_err(), LinkError::NotPaired);
    one.pair(peer, nobody.local_addr().unwrap());
    let refused = timeout(QUIET, one.fetch(peer, message)).await;
    assert_eq!(refused.expect("at once").unwrap_err(), LinkError::Lost);
    assert!(nobody.recv(&mut [0; 2000]).is_err(), "nothing was sent");
}

#[tokio::test]
async fn the_link_stays_as_it_is_while_files_are_fetched() {
    let mut two = Two::new().await;
    let links = two.links.each_ref().map(Vec::len);
    let (fetching, giving) = two.fetch().await;
    two.talk().await;
    drop((fetching, giving));
    two.rest().await;
    two.talk().await;
    assert_eq!(two.links.each_ref().map(Vec::len), links);
}

/// The other machine has lost its link and made a new one. The files go on beside it.
#[tokio::test]
async fn it_goes_on_with_a_newer_link() {
    let mut hostile = Hostile::new().await;
    let (_connection, mut ask, _answer, mut giving) = hostile.fetch().await;
    // Before that it would be taken for a dial that crossed the first one.
    sleep(Duration::from_secs(11)).await;
    let newer = hostile.endpoint.connect(hostile.to.clone(), ALPN);
    let newer = soon(newer).await.unwrap();
    let before = hostile.links.len();
    soon(async {
        while hostile.links.len() == before {
            rest(&mut hostile.keeper, &mut hostile.links).await;
        }
    })
    .await;
    assert_eq!(newer.close_reason(), None);
    ask.write_all(&[0; 12]).await.unwrap();
    assert_eq!(soon(giving.asked()).await, Ok(Some(run(0, 0, 0))));
}

async fn is_over(mut fetching: Fetching, mut giving: Giving) {
    let ends = async { tokio::join!(fetching.piece(1), giving.asked()) };
    let (fetched, asked) = soon(ends).await;
    assert!(fetched.is_err(), "{fetched:?}");
    assert!(asked.is_err(), "{asked:?}");
}

#[tokio::test]
async fn it_ends_with_the_link() {
    for side in [0, 1] {
        let mut two = Two::new().await;
        let (fetching, giving) = two.fetch().await;
        two.links[side].clear();
        is_over(fetching, giving).await;
    }
}

#[tokio::test]
async fn it_ends_when_a_side_starts_over_or_the_pairing_ends() {
    let ends: [fn(&Two); 4] = [
        |two| two.one.start_over(),
        |two| two.other.start_over(),
        |two| two.one.unpair(&two.other.key()),
        |two| two.other.unpair(&two.one.key()),
    ];
    for end in ends {
        let mut two = Two::new().await;
        let (fetching, giving) = two.fetch().await;
        end(&two);
        is_over(fetching, giving).await;
    }
}

#[tokio::test]
async fn it_ends_when_a_machine_gets_another_address() {
    let mut two = Two::new().await;
    let (fetching, giving) = two.fetch().await;
    two.one.pair(two.other.key(), anywhere("127.0.0.9"));
    is_over(fetching, giving).await;
}

/// Who gives is not let in, but its turn comes.
#[tokio::test]
async fn one_that_gives_fetches_when_the_other_is_done() {
    let mut two = Two::new().await;
    let (mut fetching, mut giving) = two.fetch().await;
    soon(fetching.ask(run(0, 0, 1))).await.unwrap();
    soon(giving.asked()).await.unwrap();
    let back = two.other.fetch(two.one.key(), MessageId::random());
    let back = tokio::spawn(back);
    two.rest().await;
    assert!(!back.is_finished(), "one at a time");
    soon(giving.give(b"x")).await.unwrap();
    assert_eq!(soon(fetching.piece(1)).await, Ok(Ok(vec![b'x'])));
    fetching.done();
    let [one, _] = &mut two.links;
    let (back, _giving) = soon(async { tokio::join!(back, asked(&mut two.one, one)) }).await;
    assert!(back.unwrap().is_ok());
}

/// Gives one byte for each question, as long as it is open.
async fn serve(mut keeper: Keeper) {
    let mut links = Vec::new();
    while let Some(event) = keeper.next().await {
        match event {
            Event::Connected(connection) => links.push(connection),
            Event::Apart { why, .. } => println!("{why}"),
            Event::Asked(mut giving) => drop(tokio::spawn(async move {
                while let Ok(Some(_)) = giving.asked().await {
                    giving.give(b"x").await.unwrap();
                }
            })),
        }
    }
}

/// Fetches the files of ten messages. `running` counts the transfers of both sides.
fn fetch_ten(
    from: &Keeper,
    to: &Keeper,
    running: Arc<AtomicUsize>,
) -> impl Future<Output = ()> + use<> {
    let fetches: Vec<_> = (0..10)
        .map(|_| from.fetch(to.key(), MessageId::random()))
        .collect();
    async move {
        for fetch in fetches {
            let mut fetching = fetch.await.expect("its turn comes");
            assert_eq!(running.fetch_add(1, Ordering::SeqCst), 0, "one at a time");
            for piece in 0..3 {
                fetching.ask(run(0, piece, 1)).await.unwrap();
                assert_eq!(fetching.piece(1).await, Ok(Ok(b"x".to_vec())));
            }
            running.fetch_sub(1, Ordering::SeqCst);
            fetching.done();
        }
    }
}

#[tokio::test]
async fn two_that_both_want_much_take_turns() {
    let two = Two::new().await;
    let running = Arc::new(AtomicUsize::new(0));
    let one = fetch_ten(&two.one, &two.other, running.clone());
    let other = fetch_ten(&two.other, &two.one, running);
    let Two {
        one: first,
        other: second,
        links: _links,
    } = two;
    let begun = Instant::now();
    tokio::select! {
        _ = soon(async { tokio::join!(one, other) }) => {}
        _ = async { tokio::join!(serve(first), serve(second)) } => panic!("they stay open"),
    }
    let took = begun.elapsed();
    assert!(took < Duration::from_secs(4), "no turn is lost: {took:?}");
}

/// The other side still has the old connection, and does not wait until it notices.
#[tokio::test]
async fn a_machine_that_restarted_fetches_again() {
    let mut hostile = Hostile::new().await;
    let (old, _ask, _answer, mut giving) = hostile.fetch().await;
    let (_new, mut ask, _answer, mut again) = hostile.fetch().await;
    assert!(soon(giving.asked()).await.is_err());
    assert!(old.close_reason().is_some());
    ask.write_all(&[0; 12]).await.unwrap();
    assert_eq!(soon(again.asked()).await, Ok(Some(run(0, 0, 0))));
}

/// It says nothing about the line, so the next one does not wait longer for it.
#[tokio::test]
async fn a_dial_that_is_given_up_is_no_failure() {
    let hostile = Hostile::new().await;
    let peer = hostile.endpoint.id().to_string().parse().unwrap();
    let begun = Instant::now();
    for _ in 0..6 {
        let fetch = hostile.keeper.fetch(peer, MessageId::random());
        // What is left of the dial before looks like a new one, but nobody ends its handshake.
        let dialled = async {
            loop {
                let dial = hostile.endpoint.accept().await.unwrap();
                if let Ok(connection) = dial.await {
                    break connection;
                }
            }
        };
        tokio::select! {
            _ = fetch => panic!("nobody lets it in"),
            _connection = soon(dialled) => {}
        }
    }
    let took = begun.elapsed();
    assert!(took < NO_WAITS, "it dials at once: {took:?}");
}

#[tokio::test]
async fn a_fetch_that_nobody_waits_for_any_more_holds_nothing_up() {
    let mut two = Two::new().await;
    for wait in [0, 1, 5, 20] {
        let fetch = two.one.fetch(two.other.key(), MessageId::random());
        let _ = timeout(Duration::from_millis(wait), fetch).await;
        // Whatever it had begun.
        let events = async { while two.other.next().await.is_some() {} };
        let _ = timeout(QUIET, events).await;
    }
    two.fetch().await;
}

/// A paired machine that does what it likes, with a link that it leaves alone.
struct Hostile {
    keeper: Keeper,
    links: Vec<Connection>,
    endpoint: Endpoint,
    to: EndpointAddr,
    _link: endpoint::Connection,
    _streams: (SendStream, RecvStream),
}

impl Hostile {
    async fn new() -> Self {
        let (keeper, endpoint) = Self::strangers().await;
        let at = endpoint.bound_sockets()[0];
        Self::linked(keeper, endpoint, at).await
    }

    /// With a network between them that can be made worse.
    async fn apart() -> (Self, Network) {
        let (keeper, endpoint) = Self::strangers().await;
        let network = Network::between(keeper.address(), endpoint.bound_sockets()[0]);
        let at = network.to_other.at();
        let mut hostile = Self::linked(keeper, endpoint, at).await;
        hostile.to = EndpointAddr::new(hostile.to.id).with_ip_addr(network.to_one.at());
        (hostile, network)
    }

    async fn strangers() -> (Keeper, Endpoint) {
        // It says all the time that it is there and has room for everything. It would never give up by
        // itself, but of two times of silence QUIC takes the shorter one, which is that of the other side.
        let lives = endpoint::QuicTransportConfig::builder()
            .max_idle_timeout(None)
            .keep_alive_interval(Duration::from_secs(1))
            .stream_receive_window(ROOM.into())
            .build();
        let endpoint = Endpoint::builder(presets::Minimal)
            .relay_mode(RelayMode::Disabled)
            .secret_key(SecretKey::generate())
            .transport_config(lives)
            .alpns(vec![ALPN.to_vec(), FILES.to_vec()])
            .clear_ip_transports()
            .bind_addr("127.0.0.3:0")
            .unwrap();
        let endpoint = endpoint.bind().await.unwrap();
        let own = LinkSecret::generate();
        let keeper = Keeper::open(&own, anywhere("127.0.0.2"), []).await;
        (keeper.unwrap(), endpoint)
    }

    async fn linked(mut keeper: Keeper, endpoint: Endpoint, at: SocketAddr) -> Self {
        keeper.pair(endpoint.id().to_string().parse().unwrap(), at);
        let to = keeper.key().to_string().parse().unwrap();
        let to = EndpointAddr::new(to).with_ip_addr(keeper.address());
        let accept = async {
            let connection = endpoint.accept().await.unwrap().await.unwrap();
            let mut said = connection.open_uni().await.unwrap();
            said.write_all(b"!").await.unwrap();
            let heard = connection.accept_uni().await.unwrap();
            (connection, (said, heard))
        };
        let mut links = Vec::new();
        let (link, streams) = soon(async {
            tokio::select! {
                accepted = accept => accepted,
                () = async { loop { rest(&mut keeper, &mut links).await } } => unreachable!(),
            }
        })
        .await;
        while links.is_empty() {
            rest(&mut keeper, &mut links).await;
        }
        Self {
            keeper,
            links,
            endpoint,
            to,
            _link: link,
            _streams: streams,
        }
    }

    async fn dial(&self) -> endpoint::Connection {
        let connection = self.endpoint.connect(self.to.clone(), FILES);
        soon(connection).await.unwrap()
    }

    /// It fetches, and has said for which message.
    async fn fetch(&mut self) -> (endpoint::Connection, SendStream, RecvStream, Giving) {
        let connection = self.dial().await;
        let (mut ask, mut answer) = soon(connection.open_bi()).await.unwrap();
        ask.write_all(MessageId::random().as_bytes()).await.unwrap();
        let giving = asked(&mut self.keeper, &mut self.links).await;
        soon(answer.read_exact(&mut [0])).await.unwrap();
        (connection, ask, answer, giving)
    }

    /// It gives.
    async fn give(&mut self) -> (Fetching, endpoint::Connection, SendStream, RecvStream) {
        let peer = self.endpoint.id().to_string().parse().unwrap();
        let fetching = self.keeper.fetch(peer, MessageId::random());
        let accept = async {
            let connection = self.endpoint.accept().await.unwrap().await.unwrap();
            let (mut answer, mut ask) = connection.accept_bi().await.unwrap();
            ask.read_exact(&mut [0; 16]).await.unwrap();
            answer.write_all(b"!").await.unwrap();
            (connection, answer, ask)
        };
        let (fetching, (connection, answer, ask)) =
            soon(async { tokio::join!(fetching, accept) }).await;
        (fetching.unwrap(), connection, answer, ask)
    }
}

#[tokio::test]
async fn a_question_that_is_cut_short_is_none() {
    let mut hostile = Hostile::new().await;
    for length in [0, 1, 11, 13] {
        let (_connection, mut ask, _answer, mut giving) = hostile.fetch().await;
        ask.write_all(&vec![0xff; length]).await.unwrap();
        ask.finish().unwrap();
        if length > 12 {
            let whole = soon(giving.asked()).await;
            assert_eq!(whole, Ok(Some(run(u32::MAX, u32::MAX, u32::MAX))));
        }
        let cut = soon(giving.asked()).await;
        assert!(cut.is_err(), "{length}: {cut:?}");
    }
}

#[tokio::test]
async fn a_message_id_that_is_none_reaches_nobody() {
    let mut hostile = Hostile::new().await;
    for id in [&[0; 16][..], &[0xff; 16], &[1; 5]] {
        let connection = hostile.dial().await;
        let (mut ask, _answer) = soon(connection.open_bi()).await.unwrap();
        ask.write_all(id).await.unwrap();
        ask.finish().unwrap();
        let closed = async {
            tokio::select! {
                why = connection.closed() => why,
                () = async { loop { rest(&mut hostile.keeper, &mut hostile.links).await } } => unreachable!(),
            }
        };
        soon(closed).await;
    }
    hostile.fetch().await;
}

/// It asks and asks, and takes no answer. What it asks waits at its own side.
#[tokio::test]
async fn questions_without_an_end_take_up_nothing() {
    let mut hostile = Hostile::new().await;
    let (_connection, mut ask, _answer, mut giving) = hostile.fetch().await;
    let mut asked = 0_usize;
    let asking = async {
        loop {
            ask.write_all(&[0; 12 * 1000]).await.unwrap();
            asked += 1000;
        }
    };
    let _ = timeout(Duration::from_secs(2), asking).await;
    assert!(asked < 50_000, "{asked}");
    assert_eq!(soon(giving.asked()).await, Ok(Some(run(0, 0, 0))));
}

/// While it gives, it dials once to say that it wants something too, however often it is asked.
#[tokio::test]
async fn it_knocks_once_for_each_transfer() {
    let mut hostile = Hostile::new().await;
    let (_connection, mut ask, _answer, mut giving) = hostile.fetch().await;
    let peer = hostile.endpoint.id().to_string().parse().unwrap();
    let _fetch = tokio::spawn(hostile.keeper.fetch(peer, MessageId::random()));
    let mut knocks = 0;
    for _ in 0..20 {
        ask.write_all(&[0; 12]).await.unwrap();
        soon(giving.asked()).await.unwrap();
        while let Ok(knock) = timeout(Duration::from_millis(50), hostile.endpoint.accept()).await {
            let knock = soon(knock.unwrap().into_future()).await.unwrap();
            knock.close(4_u32.into(), b"");
            knocks += 1;
        }
    }
    assert_eq!(knocks, 1);
}

#[tokio::test]
async fn other_streams_are_not_let_in() {
    let mut hostile = Hostile::new().await;
    let (connection, _ask, _answer, _giving) = hostile.fetch().await;
    let second = timeout(QUIET, connection.open_bi()).await;
    assert!(second.is_err(), "only one stream");
    let one_way = timeout(QUIET, connection.open_uni()).await;
    assert!(one_way.is_err(), "nobody would read it");

    let mut hostile = Hostile::new().await;
    let (_fetching, connection, _its, _ask) = hostile.give().await;
    let back = timeout(QUIET, connection.open_bi()).await;
    assert!(back.is_err(), "who gives opens none");
    let back = timeout(QUIET, connection.open_uni()).await;
    assert!(back.is_err(), "who gives opens none");
}

/// Nobody may open one before this side knows whether it lets them in.
#[tokio::test]
async fn before_it_is_let_in_nobody_has_a_stream_for_the_link() {
    let mut hostile = Hostile::new().await;
    let connection = hostile.dial().await;
    let streams = async {
        tokio::select! {
            got = timeout(3 * QUIET, connection.open_uni()) => got.is_err(),
            () = async { loop { rest(&mut hostile.keeper, &mut hostile.links).await } } => unreachable!(),
        }
    };
    assert!(streams.await);
}

/// A no is the last word, whatever comes behind it, and its connection ends with it.
#[tokio::test]
async fn nothing_comes_after_a_no() {
    let mut hostile = Hostile::new().await;
    let (mut fetching, connection, mut its, _ask) = hostile.give().await;
    its.write_all(b"nop0123456789").await.unwrap();
    assert_eq!(soon(fetching.piece(10)).await, Ok(Err(No::Over)));
    let more = soon(fetching.piece(10)).await;
    assert!(more.is_err(), "{more:?}");
    // Also while somebody keeps it.
    let closed = soon(connection.closed()).await;
    let endpoint::ConnectionError::ApplicationClosed(closed) = closed else {
        panic!("{closed:?}");
    };
    assert_eq!(closed.error_code, 5_u32.into(), "done");
    assert!(soon(fetching.ask(run(0, 0, 1))).await.is_err());
}

/// No machine is asked for one, so whoever wants it is wrong.
#[tokio::test]
async fn a_piece_that_is_too_large_is_not_even_waited_for() {
    let mut hostile = Hostile::new().await;
    let (mut fetching, _connection, mut its, _ask) = hostile.give().await;
    its.write_all(b"p0123456789").await.unwrap();
    let got = soon(fetching.piece(PIECE_MAX + 1)).await;
    assert_eq!(got, Err(LinkError::TooLarge));
}

/// Not one that it is not paired with, also not from the address of one that it is.
#[tokio::test]
async fn a_stranger_gets_no_files() {
    let own = LinkSecret::generate();
    let strangers = Endpoint::builder(presets::Minimal)
        .relay_mode(RelayMode::Disabled)
        .secret_key(SecretKey::generate())
        .clear_ip_transports()
        .bind_addr("127.0.0.3:0")
        .unwrap();
    let strangers = strangers.bind().await.unwrap();
    let known = (LinkSecret::generate().key(), strangers.bound_sockets()[0]);
    let mut keeper = Keeper::open(&own, anywhere("127.0.0.2"), [known])
        .await
        .unwrap();
    let to = EndpointAddr::new(keeper.key().to_string().parse().unwrap());
    let to = to.with_ip_addr(keeper.address());
    let mut links = Vec::new();
    let closed = async {
        let connection = strangers.connect(to, FILES).await.unwrap();
        tokio::select! {
            why = connection.closed() => why,
            () = async { loop { rest(&mut keeper, &mut links).await } } => unreachable!(),
        }
    };
    let endpoint::ConnectionError::ApplicationClosed(closed) = soon(closed).await else {
        panic!("it is let in");
    };
    assert_eq!(closed.error_code, 1_u32.into(), "not paired");
}

#[tokio::test]
async fn an_answer_that_is_none_ends_it() {
    // An unknown kind, a no without a known reason, and pieces that end too soon.
    for answer in [&b"x"[..], b"n", b"nx", b"p", b"p123456789", b"w", b"wwwx"] {
        // A new one for each, because a transfer that broke makes the next one wait.
        let mut hostile = Hostile::new().await;
        let (mut fetching, _connection, mut its, _ask) = hostile.give().await;
        its.write_all(answer).await.unwrap();
        its.finish().unwrap();
        let got = soon(fetching.piece(10)).await;
        assert!(got.is_err(), "{answer:?}: {got:?}");
        assert!(
            soon(fetching.piece(1)).await.is_err(),
            "nothing comes after it"
        );
    }
}

/// The other side does not wait for the rest of a piece.
#[tokio::test]
async fn one_that_is_dropped_in_the_middle_of_a_piece_closes_the_connection() {
    let mut hostile = Hostile::new().await;
    let (connection, _its, _hears, mut giving) = hostile.fetch().await;
    let piece = vec![7; PIECE_MAX];
    // Nobody reads, so sooner or later one waits in the middle.
    let gives = async { while giving.give(&piece).await.is_ok() {} };
    let gives = timeout(Duration::from_secs(1), gives).await;
    assert!(gives.is_err(), "it waits");
    drop(giving);
    let why = soon(connection.closed()).await;
    let endpoint::ConnectionError::ApplicationClosed(closed) = why else {
        panic!("{why:?}");
    };
    assert_eq!(closed.error_code, 0_u32.into());
}

/// It costs more to read them than to send them.
#[tokio::test]
async fn one_that_says_not_yet_again_and_again_loses_the_connection() {
    let mut hostile = Hostile::new().await;
    let (mut fetching, _connection, mut its, _ask) = hostile.give().await;
    its.write_all(&[b'w'; 1000]).await.unwrap();
    let begun = Instant::now();
    assert_eq!(soon(fetching.piece(1)).await, Err(LinkError::OtherProtocol));
    assert!(begun.elapsed() < Duration::from_secs(10), "at once");
}

/// One that means well is heard too. Nothing else shows that it has said anything.
#[tokio::test]
async fn not_yet_reaches_the_other_side() {
    let mut two = Two::new().await;
    let (mut fetching, mut giving) = two.fetch().await;
    soon(fetching.ask(run(0, 0, 1))).await.unwrap();
    let says = async {
        for _ in 0..1000 {
            // The other side has closed it by then.
            let _ = giving.not_yet().await;
        }
    };
    let (got, ()) = soon(async { tokio::join!(fetching.piece(1), says) }).await;
    assert_eq!(got, Err(LinkError::OtherProtocol), "it was too often");
}

/// Nothing gets through to the other side. It hears nothing for 15 seconds, gives up, and says nothing more
/// from then on. 15 seconds later this side gives up too. So it is QUIC that ends it, before the 60 seconds
/// for one that is there and does nothing.
#[tokio::test]
#[ignore = "it takes 30 seconds"]
async fn a_line_that_is_dead_one_way_ends_after_two_times_of_silence() {
    let (mut hostile, network) = Hostile::apart().await;
    let (mut fetching, connection, _its, _ask) = hostile.give().await;
    network.to_other.set(Weather::SILENT);
    let begun = Instant::now();
    fetching.ask(run(0, 0, 1)).await.unwrap();
    let ends = async { (connection.closed().await, begun.elapsed()) };
    let fails = async { (fetching.piece(1).await, begun.elapsed()) };
    let both = timeout(Duration::from_secs(55), async { tokio::join!(ends, fails) }).await;
    let ((why, its), (got, own)) = both.expect("not after a minute");
    assert_eq!(why, endpoint::ConnectionError::TimedOut);
    assert_eq!(got, Err(LinkError::Silent));
    assert!((12..25).contains(&its.as_secs()), "{its:?}");
    assert!((25..45).contains(&own.as_secs()), "{own:?}");
}

/// How long a machine may do nothing before it knows the other one. That is less than the 15 seconds after
/// which QUIC gives up, and it says all the time that it is there.
#[tokio::test]
async fn whoever_says_nothing_at_the_start_is_closed_after_ten_seconds() {
    let never_asks = async {
        let mut hostile = Hostile::new().await;
        let connection = hostile.dial().await;
        let begun = Instant::now();
        tokio::select! {
            _ = connection.closed() => {}
            () = async { loop { rest(&mut hostile.keeper, &mut hostile.links).await } } => unreachable!(),
        }
        begun.elapsed()
    };
    let never_lets_in = async {
        let hostile = Hostile::new().await;
        let peer = hostile.endpoint.id().to_string().parse().unwrap();
        let begun = Instant::now();
        let accept = async {
            let connection = hostile.endpoint.accept().await.unwrap().await.unwrap();
            let _streams = connection.accept_bi().await.unwrap();
            connection.closed().await;
        };
        let fetch = hostile.keeper.fetch(peer, MessageId::random());
        let (got, ()) = tokio::join!(fetch, accept);
        assert_eq!(got.unwrap_err(), LinkError::Silent);
        begun.elapsed()
    };
    // Not `soon`, which may be shorter than what it waits for.
    let both = async { tokio::join!(never_asks, never_lets_in) };
    let both = timeout(Duration::from_secs(30), both).await;
    let (asks, lets_in) = both.expect("nobody waits for ever");
    for took in [asks, lets_in] {
        // A busy computer may be seconds late. QUIC does not end it meanwhile, as the other side says that it is there.
        assert!((9..25).contains(&took.as_secs()), "{took:?}");
    }
}

/// What nobody has confirmed lies in memory, however much room the other side says that it has.
#[tokio::test]
async fn no_more_than_1_mib_waits_for_a_machine_that_confirms_nothing() {
    let (mut hostile, network) = Hostile::apart().await;
    let (_connection, _ask, _answer, mut giving) = hostile.fetch().await;
    network.set(Weather::SILENT);
    let mut given = 0;
    while timeout(3 * QUIET, giving.give(&[7; 65_535])).await.is_ok() {
        given += 65_536;
    }
    let room = 1024 * 1024;
    assert!((room - 65_536..=room).contains(&given), "{given}");
}

/// What the other side sends before anybody reads it lies in memory here.
#[tokio::test]
async fn no_more_than_1_mib_waits_for_a_reader() {
    let mut hostile = Hostile::new().await;
    let (_fetching, _connection, mut its, _ask) = hostile.give().await;
    let mut taken = 0;
    while let Ok(Ok(())) = timeout(3 * QUIET, its.write_all(&[7; 16_384])).await {
        taken += 16_384;
    }
    let room = 1024 * 1024;
    assert!((room - 16_384..=room).contains(&taken), "{taken}");
}

/// They confirm all that arrives and say that they are there. Each waits for 60 seconds, and all at once.
#[tokio::test]
#[ignore = "it takes 60 seconds"]
async fn whoever_does_nothing_is_given_up_after_a_minute() {
    let asks_nothing = async {
        let mut hostile = Hostile::new().await;
        let (_connection, _ask, _answer, mut giving) = hostile.fetch().await;
        let begun = Instant::now();
        (
            giving.asked().await.map(drop),
            LinkError::Silent,
            begun.elapsed(),
        )
    };
    let reads_nothing = async {
        let mut hostile = Hostile::new().await;
        let (_connection, _ask, _answer, mut giving) = hostile.fetch().await;
        let begun = Instant::now();
        let given = loop {
            if let Err(why) = giving.give(&[7; 65_535]).await {
                break Err(why);
            }
        };
        (given, LinkError::Stuck, begun.elapsed())
    };
    let gives_nothing = async {
        let mut hostile = Hostile::new().await;
        let (mut fetching, _connection, _its, _ask) = hostile.give().await;
        let begun = Instant::now();
        (
            fetching.piece(1).await.map(drop),
            LinkError::Silent,
            begun.elapsed(),
        )
    };
    let never_leaves = async {
        let mut hostile = Hostile::new().await;
        let (_connection, _ask, _answer, giving) = hostile.fetch().await;
        let begun = Instant::now();
        giving.no(No::Over).await;
        (Err(LinkError::Silent), LinkError::Silent, begun.elapsed())
    };
    let all = async { tokio::join!(asks_nothing, reads_nothing, gives_nothing, never_leaves) };
    let all = timeout(Duration::from_secs(90), all).await;
    let (first, second, third, fourth) = all.expect("nobody waits for ever");
    for (got, expected, took) in [first, second, third, fourth] {
        assert_eq!(got, Err(expected));
        assert!((55..75).contains(&took.as_secs()), "{took:?}");
    }
}

/// Whatever it sends, no more is read than was asked for.
#[tokio::test]
async fn bytes_beyond_a_piece_are_no_part_of_it() {
    let mut hostile = Hostile::new().await;
    let (mut fetching, _connection, mut its, _ask) = hostile.give().await;
    its.write_all(b"p0123456789beyond").await.unwrap();
    assert_eq!(
        soon(fetching.piece(10)).await,
        Ok(Ok(b"0123456789".to_vec()))
    );
    assert!(soon(fetching.piece(6)).await.is_err());
}

/// Each takes the place of the one before, and the link goes on.
#[tokio::test]
async fn many_connections_for_files_are_one_at_a_time() {
    let mut hostile = Hostile::new().await;
    let mut last = hostile.fetch().await;
    for _ in 0..50 {
        // The one before is open until this one has come.
        assert_eq!(last.0.close_reason(), None);
        let next = hostile.fetch().await;
        let (connection, _, _, mut giving) = std::mem::replace(&mut last, next);
        let closed = soon(connection.closed()).await;
        let endpoint::ConnectionError::ApplicationClosed(closed) = closed else {
            panic!("{closed:?}");
        };
        assert_eq!(closed.error_code, 3_u32.into(), "replaced");
        assert!(soon(giving.asked()).await.is_err());
    }
    let id = MessageId::random();
    let link = hostile.links.last_mut().unwrap();
    soon(link.send(&Frame::Confirmed { id })).await.unwrap();
}

/// Nobody has another clock for a no, so it waits long for a machine that never leaves. But only once for
/// each machine, however often it dials.
#[tokio::test]
async fn a_machine_that_never_leaves_after_a_no_holds_up_one_wait() {
    let mut hostile = Hostile::new().await;
    let mut waits = JoinSet::new();
    let mut held = Vec::new();
    for _ in 0..8 {
        let dial = || async {
            let connection = hostile.endpoint.connect(hostile.to.clone(), FILES);
            let connection = connection.await.unwrap();
            let (mut ask, answer) = connection.open_bi().await.ok()?;
            ask.write_all(MessageId::random().as_bytes()).await.ok()?;
            Some((connection, ask, answer))
        };
        // As many at once as may come from one address.
        let dials = async { tokio::join!(dial(), dial(), dial(), dial(), sleep(QUIET)) };
        let refuses = async {
            while let Some(event) = hostile.keeper.next().await {
                match event {
                    Event::Asked(giving) => drop(waits.spawn(giving.no(No::NotForYou))),
                    other => panic!("{other:?}"),
                }
            }
        };
        tokio::select! {
            (one, two, three, four, ()) = soon(dials) => held.extend([one, two, three, four]),
            () = refuses => panic!("it is open"),
        }
    }
    let refused = waits.len();
    while waits.try_join_next().is_some() {}
    assert!(refused >= 8, "at least one of each four: {refused}");
    assert_eq!(waits.len(), 1, "of {refused}");
}

#[tokio::test]
async fn a_machine_without_a_link_gets_no_files() {
    let mut hostile = Hostile::new().await;
    hostile.links.clear();
    let peer = hostile.endpoint.id().to_string().parse().unwrap();
    while hostile.keeper.is_connected(&peer) {
        sleep(Duration::from_millis(10)).await;
    }
    let connection = hostile.dial().await;
    let closed = soon(connection.closed()).await;
    let endpoint::ConnectionError::ApplicationClosed(closed) = closed else {
        panic!("{closed:?}");
    };
    assert_eq!(closed.error_code, 4_u32.into(), "busy");
}
