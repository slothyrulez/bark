//! `bark restart`, without a service.

mod place;

use std::process::Command;
use std::time::Duration;

use bark_node::{Request, VERSION};
use bark_testkit::process::run;
use place::{BARK, Place, ask};
use rustix::process::{Signal, kill_process};

fn restart(place: &Place) -> (bool, String) {
    let ran = run(Command::new(BARK).arg("restart").envs(place.environment()));
    let said = [ran.stdout, ran.stderr].concat();
    (ran.status.success(), String::from_utf8(said).unwrap())
}

#[tokio::test]
async fn it_replaces_the_node_and_says_which_one_runs() {
    let place = Place::new();
    let web = place.session("/src/web").await;
    let before = place.the_node();
    let (worked, said) = restart(&place);
    assert!(worked, "{said}");
    let runs = format!("The node was restarted. It is bark {} now.\n", *VERSION);
    assert!(said.starts_with(&runs), "{said}");
    assert!(said.contains("Link: off"), "{said}");
    assert_ne!(place.the_node(), before);
    // Its sessions notice, and come back.
    tokio::time::timeout(Duration::from_secs(5), web.closed())
        .await
        .unwrap();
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
    assert_eq!(place.the_node(), node);
}
