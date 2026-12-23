//! What a node opens. Alone in this file, because it counts the sockets of its whole process.
#![cfg(target_os = "linux")] // It reads /proc.

use std::fs;

use bark_node::{Client, Folders, Node, Request};
use bark_testkit::network::own_address;
use bark_testkit::wait::DEADLINE;
use tokio::sync::oneshot;
use tokio::time::timeout;

/// The UDP and TCP sockets that this process has open.
fn sockets() -> usize {
    let own: Vec<_> = fs::read_dir("/proc/self/fd")
        .unwrap()
        .filter_map(|it| fs::read_link(it.unwrap().path()).ok())
        .collect();
    let mut count = 0;
    for table in ["udp", "udp6", "tcp", "tcp6"] {
        let table = fs::read_to_string(format!("/proc/self/net/{table}")).unwrap_or_default();
        for line in table.lines().skip(1) {
            let inode = line.split_whitespace().nth(9).unwrap();
            let socket = format!("socket:[{inode}]");
            count += own.iter().filter(|it| it.as_os_str() == &*socket).count();
        }
    }
    count
}

/// How many are open while a node runs.
async fn opened_by_a_node(folders: &Folders) -> usize {
    let node = Node::start(folders, None).await.unwrap();
    let (stop, stopped) = oneshot::channel::<()>();
    let runs = tokio::spawn(node.run(async { drop(stopped.await) }));
    // An answer: it is in its loop.
    let mut client = Client::connect(folders).await.unwrap();
    client.ask(&Request::Status).await.unwrap();
    let count = sockets();
    drop(stop);
    timeout(DEADLINE, runs).await.unwrap().unwrap();
    count
}

#[tokio::test]
async fn nothing_listens_until_an_address_is_configured() {
    let root = tempfile::tempdir().unwrap();
    let folders = Folders {
        config: root.path().join("config"),
        data: root.path().join("data"),
        runtime: root.path().join("run"),
    };
    folders.prepare().unwrap();
    assert_eq!(opened_by_a_node(&folders).await, 0);
    let config = format!("listen = \"{}\"", own_address());
    fs::write(folders.config.join("config.toml"), config).unwrap();
    assert_eq!(
        opened_by_a_node(&folders).await,
        1,
        "so that it would be seen"
    );
}
