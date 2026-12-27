//! The first packet of a link that has just opened.

use std::future::poll_fn;
use std::net::{SocketAddr, UdpSocket};
use std::task::Poll;
use std::time::{Duration, Instant};

use bark_link::{Link, LinkSecret};
use tokio::runtime::Builder;

fn here() -> SocketAddr {
    "127.0.0.1:0".parse().unwrap()
}

/// QUIC sends it again after a second, so else nobody would see that it was lost.
#[test]
fn the_first_packet_is_sent_before_the_runtime_looks_at_its_sockets() {
    // For the first link of a process, the system may have to read the program from the disk, in some 150 pieces. On a
    // disk that is too hot that takes long, and it is not what this is about.
    let first = until_the_first_packet();
    let took = until_the_first_packet();
    assert!(
        took < Duration::from_millis(500),
        "{took:?}, and {first:?} before that"
    );
}

/// From when the link is open until the other side has the packet.
fn until_the_first_packet() -> Duration {
    // It looks only after so many steps, or if it has nothing to do, and here it always has.
    let runtime = Builder::new_current_thread()
        .enable_all()
        .event_interval(100_000)
        .build()
        .unwrap();
    let other = UdpSocket::bind(here()).unwrap();
    let key = LinkSecret::from_bytes(&[2; 32]).key();
    let paired = [(key, other.local_addr().unwrap())];
    let arrived = std::thread::spawn(move || {
        other
            .set_read_timeout(Some(Duration::from_secs(9)))
            .unwrap();
        other.recv(&mut [0; 2000]).unwrap();
        Instant::now()
    });
    // The future in `block_on` gets a turn only after such a look, so the link has its own task.
    runtime.block_on(async {
        tokio::spawn(poll_fn(|context| {
            context.waker().wake_by_ref();
            Poll::<()>::Pending
        }));
        let (opened, when) = tokio::sync::oneshot::channel();
        tokio::spawn(async move {
            let secret = LinkSecret::from_bytes(&[1; 32]);
            let link = Link::open(&secret, here(), paired).await.unwrap();
            opened.send(Instant::now()).unwrap();
            let _ = link.connect(key).await;
        });
        let arrived = tokio::task::spawn_blocking(|| arrived.join().unwrap());
        let arrived = arrived.await.unwrap();
        arrived - when.await.unwrap()
    })
}
