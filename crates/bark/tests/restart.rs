//! `bark restart`, without a service.

mod place;

use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::Path;
use std::process::Command;

use bark_node::{Request, VERSION};
use bark_testkit::process::run;
use bark_testkit::wait::{DEADLINE, poll_until};
use place::{BARK, Place, ask};
use rustix::process::{Signal, kill_process};

fn restart(place: &Place) -> (bool, String) {
    restart_with(place, &[])
}

fn restart_with(place: &Place, environment: &[(&str, &Path)]) -> (bool, String) {
    let mut command = Command::new(BARK);
    command.arg("restart").envs(place.environment());
    let ran = run(command.envs(environment.iter().copied()));
    let said = [ran.stdout, ran.stderr].concat();
    (ran.status.success(), String::from_utf8(said).unwrap())
}

#[tokio::test]
async fn it_replaces_the_node_and_says_which_one_runs() {
    let place = Place::new();
    let mut web = place.session("/src/web").await;
    let before = place.the_node();
    let (worked, said) = restart(&place);
    assert!(worked, "{said}");
    let runs = format!("The node was restarted. It is bark {} now.\n", *VERSION);
    assert!(said.starts_with(&runs), "{said}");
    assert!(said.contains("Link: off"), "{said}");
    assert_ne!(place.the_node(), before);
    // Its sessions notice, and come back.
    tokio::time::timeout(DEADLINE, web.closed()).await.unwrap();
    let mut web = place.session("/src/web").await;
    ask(&mut web, &Request::Status).await;
}

#[test]
fn it_starts_one_if_none_runs() {
    let place = Place::new();
    let (worked, said) = restart(&place);
    assert!(worked, "{said}");
    let runs = format!("No node ran. Now one does: bark {}.\n", *VERSION);
    assert!(said.starts_with(&runs), "{said}");
    place.the_node();
}

/// Its sessions would come back to an empty mailbox, or to no node.
#[tokio::test]
async fn it_leaves_a_node_for_other_folders_alone() {
    let place = Place::new();
    let _web = place.session("/src/web").await;
    let node = place.the_node();
    // Another bark, with keys of its own.
    let other = Place::new();
    let _db = other.session("/src/db").await;
    other.kill();
    let empty = tempfile::tempdir().unwrap();
    let odd = empty.path().join("odd\u{1b}[2J");
    std::fs::create_dir(&odd).unwrap();
    for environment in [
        ("BARK_DATA_DIR", odd.as_path()),
        ("BARK_CONFIG_DIR", &odd),
        ("BARK_DATA_DIR", empty.path()),
        ("BARK_DATA_DIR", &other.folders.data),
        ("BARK_CONFIG_DIR", empty.path()),
        ("BARK_CONFIG_DIR", &other.folders.config),
    ] {
        let (worked, said) = restart_with(&place, &[environment]);
        assert!(!worked, "{said}");
        assert!(said.contains("so nothing changed"), "{said}");
        assert!(!said.contains('\u{1b}'), "{said:?}");
        assert_eq!(place.the_node(), node, "{environment:?}");
    }
}

/// The other one holds its folder as this one does, and has the same keys.
#[tokio::test]
async fn it_leaves_a_node_alone_whose_data_is_elsewhere_than_that_of_another_one() {
    let place = Place::new();
    let _web = place.session("/src/web").await;
    let node = place.the_node();
    let other = Place::new();
    let mut trial = other.command();
    trial.env("BARK_CONFIG_DIR", &place.folders.config);
    let mut trial = trial.spawn().unwrap();
    poll_until("the other one runs", || other.folders.socket().exists());
    let (worked, said) = restart_with(&place, &[("BARK_DATA_DIR", &other.folders.data)]);
    assert!(!worked, "{said}");
    assert!(said.contains("so nothing changed"), "{said}");
    assert_eq!(place.the_node(), node);
    trial.kill().unwrap();
    trial.wait().unwrap();
}

/// The next node could not start either.
#[tokio::test]
async fn it_finds_what_would_keep_the_next_node_from_starting() {
    let place = Place::new();
    let _web = place.session("/src/web").await;
    let node = place.the_node();
    let config = &place.folders.config;
    fs::set_permissions(config, fs::Permissions::from_mode(0o775)).unwrap();
    let (worked, said) = restart(&place);
    assert!(!worked && said.contains("so nothing changed"), "{said}");
    fs::set_permissions(config, fs::Permissions::from_mode(0o700)).unwrap();
    let keys = config.join("store.key");
    fs::rename(&keys, config.join("away")).unwrap();
    let (worked, said) = restart(&place);
    assert!(!worked && said.contains("store.key"), "{said}");
    fs::rename(config.join("away"), &keys).unwrap();
    // The log is only a hint at where its data is.
    fs::remove_file(place.folders.log()).unwrap();
    let link = tempfile::tempdir().unwrap();
    let link = link.path().join("data");
    symlink(&place.folders.data, &link).unwrap();
    fs::write(config.join("config.toml"), "listen = 5\n").unwrap();
    let (_, said) = restart_with(&place, &[("BARK_DATA_DIR", &link)]);
    assert!(said.contains("config.toml"), "{said}");
    assert_eq!(place.the_node(), node);
}

#[tokio::test]
async fn it_finds_a_wrong_configuration_before_it_stops_the_node() {
    let place = Place::new();
    let _web = place.session("/src/web").await;
    let node = place.the_node();
    fs::write(place.folders.config.join("config.toml"), "listen = 5\n").unwrap();
    let (worked, said) = restart(&place);
    assert!(!worked, "{said}");
    assert!(said.contains("config.toml"), "{said}");
    assert_eq!(place.the_node(), node);
}

/// It may wait for a slow disk. To kill it is up to the user.
#[tokio::test]
async fn it_does_not_kill_a_node_that_does_not_stop() {
    let place = Place::new();
    let _web = place.session("/src/web").await;
    let node = place.the_node();
    kill_process(node, Signal::STOP).unwrap();
    let (worked, said) = restart(&place);
    assert!(!worked, "{said}");
    assert!(said.contains("has not stopped yet"), "{said}");
    // What helps if it never does. It may be writing, so waiting comes first.
    let at = |words: &str| said.find(words).unwrap_or_else(|| panic!("{said}"));
    assert!(at("It may still be writing") < at("Wait a few minutes"));
    assert!(at("Wait a few minutes") < at(&format!("kill -KILL {}", node.as_raw_nonzero())));
    assert_eq!(place.the_node(), node);
}
