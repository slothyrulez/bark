//! A process of its own: the log is the process's, and other tests' nodes would write to it too.

use std::fs;
use std::net::UdpSocket;
use std::time::Duration;

use bark_node::{Folders, Node, log_to_file};
use bark_testkit::network::own_address;
use bark_testkit::wait::DEADLINE;
use tokio::time::sleep;

/// The link ignores packets from addresses of no paired machine. The log says so, but not for each.
#[tokio::test]
async fn a_stranger_leaves_one_line_in_the_log() {
    let root = tempfile::tempdir().unwrap();
    let folders = Folders {
        config: root.path().join("config"),
        data: root.path().join("data"),
        runtime: root.path().join("run"),
    };
    folders.prepare().unwrap();
    let at = own_address();
    fs::write(
        folders.config.join("config.toml"),
        format!("listen = \"{at}\""),
    )
    .unwrap();
    let node = Node::start(&folders, None).await.unwrap();
    tokio::spawn(node.run(std::future::pending()));
    log_to_file(&folders);

    let stranger = UdpSocket::bind((at.ip(), 0)).unwrap();
    let lines = || {
        let log = fs::read_to_string(folders.log()).unwrap_or_default();
        let lines = log
            .lines()
            .filter(|line| line.contains("no paired machine"));
        lines.map(str::to_owned).collect::<Vec<_>>()
    };
    for _ in 0..50 {
        stranger.send_to(&[0; 1200], at).unwrap();
        sleep(Duration::from_millis(10)).await;
    }
    let until = std::time::Instant::now() + DEADLINE;
    while lines().is_empty() && std::time::Instant::now() < until {
        sleep(Duration::from_millis(20)).await;
    }
    let lines = lines();
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(
        lines[0].contains(&format!("packets from {}", at.ip())),
        "{lines:?}"
    );
}
