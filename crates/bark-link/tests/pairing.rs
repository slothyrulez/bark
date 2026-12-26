//! Two real machines pair on this one, and strangers made with iroh itself try to.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use bark_link::{Ask, Code, JoinError, Link, LinkError, LinkSecret, PairingPort, Partner, join};
use bark_proto::{ALPN, PAIRING_ALPN, PAIRING_MAX, PairingRequest, SigningKey};
use bark_testkit::wait::{DEADLINE, LONG};
use iroh::endpoint::{Connection, ConnectionError, presets};
use iroh::{Endpoint, EndpointAddr, EndpointId, RelayMode, SecretKey};
use rustls::NamedGroup;
use tokio::net::UdpSocket;
use tokio::time::timeout;

/// For what will come.
const SOON: Duration = DEADLINE;
const LINK_OF_ONE: &str = "127.0.0.1:4500";
const LINK_OF_OTHER: &str = "127.0.0.1:4600";

fn at(address: &str) -> SocketAddr {
    address.parse().unwrap()
}

fn signs(machine: u8) -> SigningKey {
    SigningKey::from_bytes(&[machine; 32])
}

fn link(machine: u8) -> LinkSecret {
    LinkSecret::from_bytes(&[machine + 100; 32])
}

/// Machine 1 has invited somebody.
async fn invites() -> PairingPort {
    PairingPort::open(&link(1), at("127.0.0.1:0"))
        .await
        .unwrap()
}

/// Machine 2 has the code.
async fn joins(code: Code) -> Result<Partner, JoinError> {
    let joined = join(&link(2), &signs(2), at(LINK_OF_OTHER), &code).await?;
    let partner = joined.partner();
    joined.confirm().await;
    Ok(partner)
}

/// Machine 2 asks, and machine 1 accepts it.
async fn pair(port: &mut PairingPort) -> (Result<Partner, JoinError>, bool) {
    tokio::join!(joins(port.code()), async {
        let ask = asked(port).await;
        ask.accept(&signs(1), at(LINK_OF_ONE)).await
    })
}

async fn asked(port: &mut PairingPort) -> Ask {
    let ask = timeout(SOON, port.next()).await.expect("in time");
    ask.expect("the port is open")
}

async fn nobody_asks(port: &mut PairingPort) {
    let ask = timeout(Duration::from_millis(300), port.next()).await;
    assert!(ask.is_err(), "{ask:?}");
}

#[tokio::test]
async fn each_learns_who_the_other_is_and_where() {
    let mut port = invites().await;
    let (joined, answered) = tokio::join!(joins(port.code()), async {
        let ask = asked(&mut port).await;
        assert_eq!(ask.secret().as_bytes(), port.code().secret().as_bytes());
        let partner = ask.partner();
        assert_eq!(partner.link, link(2).key());
        assert_eq!(partner.machine, signs(2).machine_key());
        assert_eq!(partner.address, at(LINK_OF_OTHER));
        ask.accept(&signs(1), at(LINK_OF_ONE)).await
    });
    let partner = joined.unwrap();
    assert_eq!(partner.link, link(1).key());
    assert_eq!(partner.machine, signs(1).machine_key());
    assert_eq!(partner.address, at(LINK_OF_ONE));
    assert!(answered);
}

#[tokio::test]
async fn whoever_is_refused_hears_it_and_the_next_one_may_still_ask() {
    let mut port = invites().await;
    let wrong = Code::new(port.code().address(), link(1).key());
    let (joined, ()) = tokio::join!(joins(wrong), async {
        let ask = asked(&mut port).await;
        assert_ne!(ask.secret().as_bytes(), port.code().secret().as_bytes());
        ask.refuse();
    });
    assert_eq!(joined.unwrap_err(), JoinError::Refused);
    let (joined, answered) = pair(&mut port).await;
    assert!(joined.is_ok() && answered);
}

/// The machine that asked has not stored it, so it has to be able to ask again.
#[tokio::test]
async fn the_answer_counts_only_when_it_is_confirmed() {
    let mut port = invites().await;
    let code = port.code();
    let forgets = async {
        let joined = join(&link(2), &signs(2), at(LINK_OF_OTHER), &code).await;
        drop(joined.unwrap());
    };
    let ((), answered) = tokio::join!(forgets, async {
        asked(&mut port)
            .await
            .accept(&signs(1), at(LINK_OF_ONE))
            .await
    });
    assert!(!answered);
    let (joined, answered) = pair(&mut port).await;
    assert!(joined.is_ok() && answered);
}

#[tokio::test]
async fn it_tells_nothing_to_another_machine_than_the_one_in_the_code() {
    let mut port = invites().await;
    let code = Code::new(port.code().address(), link(3).key());
    let joined = joins(code).await;
    assert_eq!(
        joined.unwrap_err(),
        JoinError::Link(LinkError::OtherMachine)
    );
    nobody_asks(&mut port).await;
}

#[tokio::test]
async fn a_machine_does_not_pair_with_itself() {
    let port = invites().await;
    let joined = join(&link(1), &signs(1), at(LINK_OF_ONE), &port.code()).await;
    assert_eq!(joined.unwrap_err(), JoinError::Itself);
}

/// Otherwise the link would dial where another machine is, or ignore this one.
#[tokio::test]
async fn an_address_that_the_other_one_does_not_come_from_is_refused_with_the_reason() {
    let mut port = invites().await;
    let stranger = stranger(PAIRING_ALPN, true).await;
    for address in ["127.0.0.2:4600", "127.0.0.1:0"] {
        let connection = connected(&stranger, &port).await;
        say(&connection, &request(&port, 2, 2, address)).await;
        assert_eq!(closed(&connection).await, Some(2), "{address}");
    }
    nobody_asks(&mut port).await;
}

#[tokio::test]
async fn an_answer_that_names_another_address_is_not_believed() {
    let mut port = invites().await;
    let (joined, answered) = tokio::join!(joins(port.code()), async {
        asked(&mut port)
            .await
            .accept(&signs(1), at("127.0.0.2:4500"))
            .await
    });
    assert_eq!(joined.unwrap_err(), JoinError::Answer);
    assert!(!answered);
}

/// A machine that bark did not make: number 2.
async fn stranger(alpn: &[u8], is_safe: bool) -> Endpoint {
    let mut provider = (*iroh::tls::default_provider()).clone();
    let safe = NamedGroup::X25519MLKEM768;
    provider
        .kx_groups
        .retain(|group| (group.name() == safe) == is_safe);
    Endpoint::builder(presets::Minimal)
        .relay_mode(RelayMode::Disabled)
        .crypto_provider(Arc::new(provider))
        .secret_key(SecretKey::from_bytes(&link(2).to_bytes()))
        .clear_ip_transports()
        .bind_addr(at("127.0.0.1:0"))
        .unwrap()
        .alpns(vec![alpn.to_vec()])
        .bind()
        .await
        .unwrap()
}

fn address(code: &Code) -> EndpointAddr {
    let id = EndpointId::from_bytes(code.key().as_bytes()).unwrap();
    EndpointAddr::new(id).with_ip_addr(code.address())
}

async fn connected(stranger: &Endpoint, port: &PairingPort) -> Connection {
    let connected = stranger.connect(address(&port.code()), PAIRING_ALPN);
    timeout(SOON, connected).await.unwrap().unwrap()
}

/// What the machine with link key `from` would ask with, signed by `machine`.
fn request(port: &PairingPort, machine: u8, from: u8, address: &str) -> Vec<u8> {
    let (from, to) = (link(from).key(), link(1).key());
    let from = signs(machine).introduce(from.as_bytes(), to.as_bytes(), at(address));
    let secret = port.code().secret().clone();
    PairingRequest { secret, from }.encode().to_vec()
}

async fn say(connection: &Connection, bytes: &[u8]) {
    let mut stream = connection.open_uni().await.unwrap();
    // The other side may have heard enough already.
    let _ = stream.write_all(bytes).await;
    let _ = stream.finish();
}

/// The number that it was closed with.
async fn closed(connection: &Connection) -> Option<u64> {
    match timeout(SOON, connection.closed()).await.expect("in time") {
        ConnectionError::ApplicationClosed(closed) => {
            assert!(closed.reason.is_empty());
            Some(closed.error_code.into())
        }
        _ => None,
    }
}

/// The numbers are part of the protocol, so another version of bark has to mean the same with them.
#[tokio::test]
async fn whoever_is_turned_away_hears_why() {
    let inviter = stranger(PAIRING_ALPN, true).await;
    let at = inviter.bound_sockets()[0];
    let code = Code::new(at, link(2).key());
    for (number, why) in [
        (1_u32, JoinError::Refused),
        (2, JoinError::OtherAddress),
        (3, JoinError::Link(LinkError::Lost)),
        (0, JoinError::Link(LinkError::Lost)),
    ] {
        let (three, signs, here) = (link(3), signs(3), "127.0.0.1:4700".parse().unwrap());
        let (joined, ()) = tokio::join!(join(&three, &signs, here, &code), async {
            let incoming = timeout(SOON, inviter.accept()).await.unwrap().unwrap();
            let connection = incoming.await.unwrap();
            connection.close(number.into(), b"words that nobody has checked");
        });
        assert_eq!(joined.unwrap_err(), why, "{number}");
    }
}

/// All of them get the answer of a wrong code.
#[tokio::test]
async fn nobody_gets_through_with_anything_else_than_a_request() {
    let mut port = invites().await;
    let stranger = stranger(PAIRING_ALPN, true).await;
    let good = request(&port, 2, 2, LINK_OF_OTHER);
    let said_by_another = request(&port, 2, 3, LINK_OF_OTHER);
    // Machine 2 says that the signing key of machine 5 is its own.
    let [own, claimed] = [2, 5].map(|machine| signs(machine).machine_key().to_string());
    let claims = String::from_utf8(good.clone()).unwrap();
    let claims = claims.replace(&own, &claimed).into_bytes();
    assert_ne!(claims, good);
    let longer = [good.as_slice(), &[b' '; PAIRING_MAX]].concat();
    for said in [
        &said_by_another,
        &claims,
        &longer,
        &good[1..].to_vec(),
        &Vec::new(),
    ] {
        let connection = connected(&stranger, &port).await;
        say(&connection, said).await;
        assert_eq!(
            closed(&connection).await,
            Some(1),
            "{}",
            said.escape_ascii()
        );
    }
    nobody_asks(&mut port).await;
    let connection = connected(&stranger, &port).await;
    say(&connection, &good).await;
    asked(&mut port).await.refuse();
    assert_eq!(closed(&connection).await, Some(1));
}

#[tokio::test]
async fn one_that_says_nothing_keeps_nobody_waiting() {
    let mut port = invites().await;
    let stranger = stranger(PAIRING_ALPN, true).await;
    let _silent = connected(&stranger, &port).await;
    let (joined, answered) = pair(&mut port).await;
    assert!(joined.is_ok() && answered);
}

#[tokio::test]
async fn the_port_is_for_pairing_only_and_the_link_is_not() {
    let port = invites().await;
    let speaks_link = stranger(ALPN, true).await;
    let connected = speaks_link.connect(address(&port.code()), ALPN).await;
    assert!(connected.is_err());

    let paired = [(link(2).key(), at("127.0.0.1:0"))];
    let one = Link::open(&link(1), at("127.0.0.1:0"), paired)
        .await
        .unwrap();
    let joined = joins(Code::new(one.address(), one.key())).await;
    assert_eq!(
        joined.unwrap_err(),
        JoinError::Link(LinkError::OtherProtocol)
    );
}

#[tokio::test]
async fn it_refuses_a_key_exchange_that_is_not_safe() {
    let port = invites().await;
    let stranger = stranger(PAIRING_ALPN, false).await;
    let connected = stranger.connect(address(&port.code()), PAIRING_ALPN).await;
    assert!(connected.is_err());
}

#[tokio::test]
async fn the_port_is_free_again_when_it_is_closed() {
    let port = invites().await;
    let address = port.code().address();
    port.close().await;
    UdpSocket::bind(address).await.unwrap();
}

/// So nobody can go on guessing, or fill the memory with one key after the other.
#[tokio::test]
async fn it_closes_by_itself_after_too_many_have_asked() {
    let mut port = invites().await;
    let stranger = stranger(PAIRING_ALPN, true).await;
    let code = port.code();
    let tries = async {
        for _ in 0..200 {
            let connection = stranger
                .connect(address(&code), PAIRING_ALPN)
                .await
                .unwrap();
            say(&connection, b"").await;
            closed(&connection).await;
        }
    };
    let (ask, _) = tokio::join!(timeout(LONG, port.next()), timeout(LONG, tries));
    assert!(ask.expect("in time").is_none());
}

/// Each sends one packet.
async fn addresses(numbers: std::ops::Range<u32>, to: SocketAddr) {
    for number in numbers {
        let from = format!("127.1.{}.{}:0", number / 250, number % 250 + 1);
        let socket = UdpSocket::bind(from).await.unwrap();
        socket.send_to(b"x", to).await.unwrap();
        // Not more at once than the port can take.
        if number % 50 == 49 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }
}

/// iroh would keep each of them.
#[tokio::test]
#[cfg_attr(target_os = "macos", ignore = "a Mac has too few addresses")]
async fn only_so_many_addresses_reach_it() {
    let mut port = invites().await;
    let to = port.code().address();
    addresses(0..999, to).await;
    // It takes the last place.
    let (joined, answered) = pair(&mut port).await;
    assert!(joined.is_ok() && answered);
    let late = joins(port.code());
    // No answer is what is right here, so this wait always runs to its end: short.
    let nothing = Duration::from_secs(1);
    let (joined, ask) = tokio::join!(timeout(nothing, late), timeout(SOON, port.next()));
    assert!(joined.is_err(), "{joined:?}");
    assert!(ask.expect("in time").is_none());
}
