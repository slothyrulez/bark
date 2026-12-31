//! Files on their way between two machines, and a node that is killed. It has its own process here.

mod common;

use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

use bark_files::Given;
use bark_node::{Client, Folders, Sent};
use bark_proto::{Frame, MessageId};
use bark_testkit::wait::{INTERVAL, LONG};
use tokio::time::{sleep, timeout};

use common::*;

const KILLED: &str = "BARK_NODE_KILLED";

/// Not a test by itself: the program that the others kill.
#[tokio::test]
async fn runs_until_it_is_killed() {
    let Ok(root) = std::env::var(KILLED) else {
        return;
    };
    let root = Path::new(&root);
    let folders = Folders {
        config: root.join("config"),
        data: root.join("data"),
        runtime: root.join("run"),
    };
    let node = node(&folders, None).await;
    node.run(std::future::pending()).await;
}

/// A node in a process of its own. It is killed when this is dropped.
struct Process(Child);

impl Process {
    async fn start(computer: &Computer) -> Self {
        let child = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "runs_until_it_is_killed", "--nocapture"])
            .env(KILLED, computer.root.path())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .spawn();
        let process = Self(child.unwrap());
        let answers = async {
            while Client::connect(&computer.folders).await.is_err() {
                sleep(INTERVAL).await;
            }
        };
        timeout(LONG, answers).await.expect("it does not start");
        process
    }

    /// There is no time for it to write anything.
    fn kill(self) {}
}

impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// How far a message with files is on the disk of the machine that it goes to.
#[derive(Debug, Clone, Copy)]
enum Step {
    /// Nothing of a file is there yet.
    Begun,
    /// So many MiB are written.
    Written(u64),
    /// Its files have their place, and most likely the store does not have the message yet.
    Placed,
    Settled,
}

const STEPS: [Step; 6] = [
    Step::Begun,
    Step::Written(1),
    Step::Written(12),
    Step::Written(24),
    Step::Placed,
    Step::Settled,
];

impl Step {
    fn is_reached(self, data: &Path, id: MessageId) -> bool {
        let (half, placed) = (data.join("half"), data.join("files").join(id.to_string()));
        let halves = files(&half);
        match self {
            Self::Begun => !halves.is_empty() || placed.exists(),
            Self::Written(most) => {
                let written = halves.iter().filter_map(|it| fs::metadata(it).ok());
                let written: u64 = written.map(|it| it.blocks() * 512).sum();
                written >= most * MIB as u64 || placed.exists()
            }
            Self::Placed => placed.exists(),
            Self::Settled => placed.exists() && halves.is_empty(),
        }
    }
}

fn files(folder: &Path) -> Vec<PathBuf> {
    let mut all = Vec::new();
    for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
        match entry.file_type().is_ok_and(|it| it.is_dir()) {
            true => all.extend(files(&entry.path())),
            false => all.push(entry.path()),
        }
    }
    all
}

/// Looks without a pause: some of the steps are over in a millisecond.
async fn until(step: Step, laptop: &Computer, id: MessageId) {
    let data = laptop.folders.data.clone();
    let reached = tokio::task::spawn_blocking(move || {
        let end = std::time::Instant::now() + LONG;
        while !step.is_reached(&data, id) {
            assert!(std::time::Instant::now() < end, "{step:?}");
        }
    });
    reached.await.unwrap();
}

/// `desk` sends 32 MiB and some small files to `laptop`, one of them is killed at each step, and it goes on by itself.
async fn it_arrives_whole_and_once(is_receiver_killed: bool, steps: &[Step]) {
    let mut desk = Computer::new("").await;
    let mut laptop = Computer::new("").await;
    desk.pairs_with(&laptop).await;
    desk.stop().await;
    laptop.stop().await;
    let mut nodes = [Process::start(&desk).await, Process::start(&laptop).await];
    let some = [
        ("a", b"one".to_vec()),
        ("b/large", bytes(32 * MIB)),
        ("c", Vec::new()),
    ];
    desk.writes(&some);
    for &step in steps {
        let (mut api, mut web) = (desk.session("api").await, laptop.session("web").await);
        let id = MessageId::random();
        let request = desk.send(&[("web@laptop", id)]);
        sends(&mut api, &request).await;
        until(step, &laptop, id).await;
        let (which, computer) = match is_receiver_killed {
            true => (1, &laptop),
            false => (0, &desk),
        };
        // First the old one is gone, then the new one starts.
        let [one, two] = nodes;
        let (killed, stays) = match which {
            0 => (one, two),
            _ => (two, one),
        };
        killed.kill();
        let new = Process::start(computer).await;
        nodes = match which {
            0 => [new, stays],
            _ => [stays, new],
        };
        match is_receiver_killed {
            true => web = laptop.session("web").await,
            false => api = desk.session("api").await,
        }

        until_there(&mut web, id).await;
        assert_eq!(inbox(&mut web).await.len(), 1, "{step:?}");
        assert!(tree(&laptop.arrived(id)) == as_made(&some), "{step:?}");
        soon("nothing half stays", || {
            files(&laptop.folders.data.join("half")).is_empty()
        })
        .await;
        ack(&mut web, id).await;
        let ended = async {
            while sends(&mut api, &request).await != [Sent::Acked] {
                sleep(INTERVAL).await;
            }
        };
        timeout(LONG, ended)
            .await
            .expect("its sender does not hear of the end");
        assert_eq!(notices(&mut api).await, [], "{step:?}");
        // It does not come once more.
        assert_eq!(inbox(&mut web).await, [], "{step:?}");
    }
}

#[tokio::test]
async fn it_arrives_whole_and_once_when_the_receiver_is_killed_at_any_step() {
    it_arrives_whole_and_once(true, &STEPS).await;
}

// After each of these the receiver waits until the connection to the dead process is over. So they run side by side.

#[tokio::test]
async fn it_arrives_whole_and_once_when_the_sender_is_killed_at_the_first_piece() {
    it_arrives_whole_and_once(false, &STEPS[..1]).await;
}

#[tokio::test]
async fn it_arrives_whole_and_once_when_the_sender_is_killed_early() {
    it_arrives_whole_and_once(false, &STEPS[1..2]).await;
}

#[tokio::test]
async fn it_arrives_whole_and_once_when_the_sender_is_killed_in_the_middle() {
    it_arrives_whole_and_once(false, &STEPS[2..3]).await;
}

#[tokio::test]
async fn it_arrives_whole_and_once_when_the_sender_is_killed_late() {
    it_arrives_whole_and_once(false, &STEPS[3..]).await;
}

/// What it had written is not fetched again.
#[tokio::test]
async fn a_kill_after_each_piece_costs_no_more_than_what_was_on_its_way() {
    let mut computer = Computer::new("").await;
    let mut giver = Giver::of(&computer, "raw").await;
    computer.stop().await;
    let mut process = Process::start(&computer).await;
    giver.until_connected().await;
    let (folder, found) = giver.makes(&some());
    let mut given = Given::new(folder, found.clone());
    let id = MessageId::random();
    let mut kills = 0;
    loop {
        let web = computer.session("web").await;
        giver.offers("web", id, sent(&found)).await;
        let giving = giver.is_asked().await;
        if giver.gives(giving, &mut given, 2).await {
            assert_eq!(giver.hears().await, Frame::Accepted { id });
            drop(web);
            break;
        }
        // The connection has ended after two pieces, and it asks for the next one: these are written.
        drop(giver.is_asked().await);
        drop(web);
        process.kill();
        process = Process::start(&computer).await;
        giver.until_connected().await;
        kills += 1;
        assert!(kills < 8, "it does not go on");
    }
    assert!(kills > 1);
    assert!(tree(&computer.arrived(id)) == as_made(&some()));
    assert!(giver.given <= 7 + kills, "{} pieces", giver.given);
    drop(process);
}
