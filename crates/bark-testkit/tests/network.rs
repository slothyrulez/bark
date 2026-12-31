//! The bad network, between two plain sockets.

use std::net::UdpSocket;
use std::time::{Duration, Instant};

use bark_testkit::network::{Network, Way, Weather};

const SOON: Duration = Duration::from_millis(300);

struct Ends {
    network: Network,
    one: UdpSocket,
    other: UdpSocket,
}

fn ends() -> Ends {
    let [one, other] = ["127.0.0.2:0", "127.0.0.3:0"].map(|at| {
        let socket = UdpSocket::bind(at).unwrap();
        socket.set_read_timeout(Some(SOON)).unwrap();
        socket
    });
    let network = Network::between(one.local_addr().unwrap(), other.local_addr().unwrap());
    Ends {
        network,
        one,
        other,
    }
}

fn send(from: &UdpSocket, way: &Way, numbers: impl IntoIterator<Item = u8>) {
    for number in numbers {
        from.send_to(&[number], way.at()).unwrap();
    }
}

/// Until nothing more comes for a while.
fn heard(at: &UdpSocket) -> Vec<u8> {
    let mut packet = [0; 2048];
    let mut heard = Vec::new();
    while let Ok(size) = at.recv(&mut packet) {
        assert_eq!(size, 1);
        heard.push(packet[0]);
    }
    heard
}

#[test]
fn in_good_weather_everything_arrives_in_order_and_from_the_right_address() {
    let ends = ends();
    let (to_one, to_other) = (&ends.network.to_one, &ends.network.to_other);
    send(&ends.one, to_other, 0..100);
    assert_eq!(heard(&ends.other), Vec::from_iter(0..100));
    // An answer goes back to where the packet came from.
    send(&ends.one, to_other, [1]);
    let (_, from) = ends.other.recv_from(&mut [0; 2048]).unwrap();
    assert_eq!(from, to_one.at());
    send(&ends.other, to_one, [2]);
    assert_eq!(heard(&ends.one), [2]);
}

/// Only one way of the two, which is how a receipt gets lost.
#[test]
fn it_is_silent_and_comes_back() {
    let ends = ends();
    let (to_one, to_other) = (&ends.network.to_one, &ends.network.to_other);
    to_other.set(Weather::SILENT);
    send(&ends.one, to_other, 0..100);
    assert!(heard(&ends.other).is_empty());
    send(&ends.other, to_one, [1]);
    assert_eq!(heard(&ends.one), [1]);
    to_other.set(Weather::GOOD);
    send(&ends.one, to_other, [2]);
    assert_eq!(heard(&ends.other), [2], "what was lost stays lost");
}

#[test]
fn it_loses_about_as_many_as_it_is_told() {
    let ends = ends();
    let lossy = Weather {
        lost: 0.3,
        ..Weather::GOOD
    };
    ends.network.to_other.set(lossy);
    let mut arrived = 0;
    // Not all at once, because the socket's own buffer would lose some too.
    for _ in 0..5 {
        send(&ends.one, &ends.network.to_other, 0..100);
        arrived += heard(&ends.other).len();
    }
    assert!((280..420).contains(&arrived), "{arrived} of 500");
    assert_eq!(ends.network.to_other.lost(), 500 - arrived);
    assert_eq!(ends.network.to_one.lost(), 0);
}

#[test]
fn it_holds_packets_back_and_changes_their_order() {
    let ends = ends();
    let late = Duration::from_millis(100);
    let slow = Weather {
        late,
        ..Weather::GOOD
    };
    ends.network.to_other.set(slow);
    let since = Instant::now();
    send(&ends.one, &ends.network.to_other, 0..50);
    ends.other.recv(&mut [0; 2048]).unwrap();
    assert!(since.elapsed() >= late, "{:?}", since.elapsed());
    assert_eq!(heard(&ends.other), Vec::from_iter(1..50), "still in order");

    let mixed = Weather {
        mixed: Duration::from_millis(50),
        ..Weather::GOOD
    };
    ends.network.to_other.set(mixed);
    send(&ends.one, &ends.network.to_other, 0..50);
    let mut arrived = heard(&ends.other);
    assert_ne!(arrived, Vec::from_iter(0..50));
    arrived.sort_unstable();
    assert_eq!(arrived, Vec::from_iter(0..50), "but all of them");
}

#[test]
fn a_slow_line_holds_up_what_comes_too_fast_and_loses_what_is_too_much() {
    let ends = ends();
    ends.network.to_other.set(Weather {
        bytes_a_second: Some(100_000),
        ..Weather::GOOD
    });
    let since = Instant::now();
    for number in 1..=200 {
        let to = ends.network.to_other.at();
        ends.one.send_to(&[0; 1000], to).unwrap();
        // Ten times as fast as the line, but no burst that the system itself would lose some of. By the clock, as a busy
        // computer sleeps longer than it is told.
        let next = since + Duration::from_millis(number);
        std::thread::sleep(next.saturating_duration_since(Instant::now()));
    }
    // The 64 KiB that wait, and what the line carried meanwhile.
    let at_most = 76 + (since.elapsed().as_secs_f64() * 100.0) as usize;
    let mut arrived = 0;
    while ends.other.recv(&mut [0; 2048]).is_ok() {
        arrived += 1;
    }
    let took = since.elapsed();
    assert!(
        (60..=at_most).contains(&arrived),
        "{arrived} of 200, not {at_most}"
    );
    assert_eq!(ends.network.to_other.lost(), 200 - arrived);
    assert!(took >= Duration::from_millis(600), "{took:?}");
}
