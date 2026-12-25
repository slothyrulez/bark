//! Strangers can reach the pairing port. What they send must not pile up.
#![cfg(target_os = "linux")] // It reads /proc.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};

use bark_link::{Code, LinkSecret, PairingPort};
use bark_proto::PAIRING_ALPN;
use bark_testkit::wait::{DEADLINE, LONG};
use iroh::endpoint::presets;
use iroh::{Endpoint, EndpointAddr, EndpointId, RelayMode};
use rustls::NamedGroup;
use tokio::net::UdpSocket;
use tokio::time::timeout;

/// For what will come.
const SOON: Duration = DEADLINE;

fn here() -> SocketAddr {
    "127.0.0.1:0".parse().unwrap()
}

async fn invites() -> PairingPort {
    let secret = LinkSecret::from_bytes(&[1; 32]);
    PairingPort::open(&secret, here()).await.unwrap()
}

/// A machine that bark did not make.
async fn stranger() -> Endpoint {
    let mut provider = (*iroh::tls::default_provider()).clone();
    let safe = NamedGroup::X25519MLKEM768;
    provider.kx_groups.retain(|group| group.name() == safe);
    Endpoint::builder(presets::Minimal)
        .relay_mode(RelayMode::Disabled)
        .crypto_provider(Arc::new(provider))
        .clear_ip_transports()
        .bind_addr(here())
        .unwrap()
        .bind()
        .await
        .unwrap()
}

/// The machine in the code, but maybe somewhere else.
fn machine(code: &Code, at: SocketAddr) -> EndpointAddr {
    let id = EndpointId::from_bytes(code.key().as_bytes()).unwrap();
    EndpointAddr::new(id).with_ip_addr(at)
}

/// How each of many connections begins.
async fn first_packets(stranger: &Endpoint, code: &Code) -> Vec<Vec<u8>> {
    let mut packets = Vec::new();
    for _ in 0..50 {
        let nobody = UdpSocket::bind(here()).await.unwrap();
        let to = machine(code, nobody.local_addr().unwrap());
        let mut packet = vec![0; 2000];
        tokio::select! {
            connected = stranger.connect(to, PAIRING_ALPN) => panic!("{connected:?}"),
            received = nobody.recv_from(&mut packet) => packet.truncate(received.unwrap().0),
        }
        packets.push(packet);
    }
    packets
}

/// What this process has in memory, in megabytes.
fn memory() -> usize {
    let status = std::fs::read_to_string("/proc/self/status").unwrap();
    let line = status.lines().find_map(|line| line.strip_prefix("VmRSS:"));
    let kilobytes = line.unwrap().trim().trim_end_matches(" kB");
    kilobytes.parse::<usize>().unwrap() / 1024
}

/// iroh would keep them, up to 100 MB, until somebody takes them.
#[tokio::test]
async fn what_comes_after_too_many_is_dropped() {
    let mut port = invites().await;
    let code = port.code();
    let stranger = stranger().await;
    let packets = first_packets(&stranger, &code).await;
    let to = machine(&code, code.address());
    let use_up = async {
        for _ in 0..200 {
            let connection = stranger.connect(to.clone(), PAIRING_ALPN).await.unwrap();
            let mut stream = connection.open_uni().await.unwrap();
            let _ = stream.finish();
            connection.closed().await;
        }
    };
    timeout(LONG, use_up).await.expect("in time");
    let ended = timeout(SOON, port.next()).await;
    assert!(ended.expect("in time").is_none());

    let before = memory();
    let flood = std::thread::spawn(move || {
        let socket = std::net::UdpSocket::bind(here()).unwrap();
        let since = Instant::now();
        while since.elapsed() < Duration::from_secs(2) {
            for packet in &packets {
                // The port may not be able to take more just now.
                let _ = socket.send_to(packet, code.address());
            }
        }
    });
    while !flood.is_finished() {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    flood.join().unwrap();
    let after = memory();
    // Without the drop it was 100 more.
    assert!(after < before + 40, "from {before} to {after} MB");
}

/// QUIC has messages outside of streams. They would wait for somebody to read them, up to 1.25 MB for
/// each connection.
#[tokio::test]
async fn it_takes_nothing_that_bark_never_reads() {
    let port = invites().await;
    let code = port.code();
    let stranger = stranger().await;
    let connecting = stranger.connect(machine(&code, code.address()), PAIRING_ALPN);
    let connection = timeout(SOON, connecting).await.unwrap().unwrap();
    assert_eq!(connection.max_datagram_size(), None);
}
