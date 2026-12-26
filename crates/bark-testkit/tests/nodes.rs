//! Two nodes in one line, with a stand-in for `bark` that only waits.

use std::fs;
use std::path::{Path, PathBuf};

use bark_testkit::network::Weather;
use bark_testkit::nodes::Two;
use bark_testkit::process::write_program;

/// Notes where it runs, by the folders it was given, and waits.
fn stand_in(folder: &Path) -> PathBuf {
    let program = folder.join("bark");
    let script = "#!/bin/sh\n[ \"$1\" = node ] || exit 2\n\
        mkdir -p \"$BARK_DATA_DIR\"\n\
        echo \"$BARK_CONFIG_DIR $BARK_DATA_DIR $BARK_RUNTIME_DIR\" >> \"$BARK_DATA_DIR/started\"\n\
        exec sleep 600\n";
    write_program(&program, script);
    program
}

fn is_running(pid: u32) -> bool {
    let ps = std::process::Command::new("ps")
        .args(["-p", &pid.to_string()])
        .output();
    ps.unwrap().status.success()
}

#[test]
fn each_node_has_its_own_folders_and_listens_where_the_other_reaches_it() {
    let folder = tempfile::tempdir().unwrap();
    let mut two = Two::new(&stand_in(folder.path()));
    let [one, other] = [&two.one, &two.other];
    assert_ne!(one.data, other.data);
    assert_ne!(one.listen, other.listen);
    for node in [one, other] {
        let config = fs::read_to_string(node.config.join("config.toml")).unwrap();
        assert_eq!(config, format!("listen = \"{}\"\n", node.listen));
        assert_eq!(node.pid(), None, "nothing runs before start");
    }
    assert_eq!(two.reaches_other(), two.network.to_other.at());
    assert_eq!(two.reaches_one(), two.network.to_one.at());
    two.set(Weather::SILENT);

    two.start();
    for node in [&two.one, &two.other] {
        let started = node.data.join("started");
        // The shell makes the file, and writes into it a moment later.
        let mut said = String::new();
        bark_testkit::wait::poll_until("it started", || {
            said = fs::read_to_string(&started).unwrap_or_default();
            said.ends_with('\n')
        });
        let folders =
            [&node.config, &node.data, &node.runtime].map(|path| path.display().to_string());
        assert_eq!(said, folders.join(" ") + "\n");
    }
}

#[test]
fn one_can_be_killed_and_started_again_and_both_are_gone_at_the_end() {
    let folder = tempfile::tempdir().unwrap();
    let mut two = Two::new(&stand_in(folder.path()));
    two.start();
    let started = two.one.data.join("started");
    let starts = || {
        fs::read_to_string(&started)
            .unwrap_or_default()
            .lines()
            .count()
    };
    bark_testkit::wait::poll_until("it started", || starts() == 1);
    let (first, other) = (two.one.pid().unwrap(), two.other.pid().unwrap());
    two.one.kill();
    assert_eq!(two.one.pid(), None);
    assert!(!is_running(first));
    assert!(is_running(other), "the other one stays");
    two.one.start();
    let second = two.one.pid().unwrap();
    assert_ne!(second, first);
    bark_testkit::wait::poll_until("it started again, with the same folders", || starts() == 2);
    let peers = two.one.command(&["peers"]).get_envs().count();
    assert_eq!(peers, 5);
    drop(two);
    assert!(!is_running(second) && !is_running(other));
}
