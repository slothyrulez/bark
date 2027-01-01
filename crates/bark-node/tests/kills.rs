//! Files on their way between two machines, and a node that is killed, that cannot write, or whose memory is measured.
//! It has its own process here.

mod common;

use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use bark_files::Given;
use bark_node::{Client, Folders, Sent};
use bark_proto::{Frame, MessageId};
use bark_testkit::wait::{INTERVAL, LONG};
use tokio::time::{sleep, timeout};

use common::*;

const KILLED: &str = "BARK_NODE_KILLED";

/// How long a message rests there that there was no room for.
const REST: Duration = Duration::from_secs(1);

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
    let node = node(&folders, Some((REST, 60 * MINUTE))).await;
    node.run(std::future::pending()).await;
}

/// A node in a process of its own. It is killed when this is dropped.
struct Process(Child);

impl Process {
    async fn start(computer: &Computer) -> Self {
        // A file that would get too long is then an error, and not the end of it.
        let run = "trap '' XFSZ; exec \"$0\" --exact runs_until_it_is_killed --nocapture";
        let child = Command::new("sh")
            .args(["-c", run])
            .arg(std::env::current_exe().unwrap())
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

    /// From now on it cannot write further than this into any file. That is as near to a full disk as a test gets
    /// without being root.
    fn writes_at_most(&self, bytes: Option<usize>) {
        let most = bytes.map_or("unlimited".to_owned(), |it| it.to_string());
        let limited = Command::new("prlimit")
            .args(["--pid", &self.0.id().to_string()])
            .arg(format!("--fsize={most}:unlimited"))
            .status();
        assert!(limited.unwrap().success());
    }

    /// The most memory that it ever had, in KiB.
    fn memory(&self) -> u64 {
        let status = fs::read_to_string(format!("/proc/{}/status", self.0.id())).unwrap();
        let line = status.lines().find_map(|it| it.strip_prefix("VmHWM:"));
        let line = line.unwrap().trim();
        line.strip_suffix(" kB").unwrap().parse().unwrap()
    }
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

// A process that is killed says no goodbye. So the receiver goes on only when its connection for the files has been silent
// for 15 s: a new link does not end it, since it may only be slow. That is why these run side by side.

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

/// `raw` has files for a node in a process of its own.
async fn a_process() -> (Computer, Process, Giver) {
    let mut computer = Computer::new("").await;
    let mut giver = Giver::of(&computer, "raw").await;
    computer.stop().await;
    let process = Process::start(&computer).await;
    giver.until_connected().await;
    (computer, process, giver)
}

#[tokio::test]
#[cfg_attr(not(target_os = "linux"), ignore = "it needs prlimit")]
async fn when_nothing_more_can_be_written_the_half_stays_and_goes_on_later() {
    let (computer, process, mut giver) = a_process().await;
    let mut web = computer.session("web").await;
    let all = [("a", bytes(16 * MIB))];
    let (folder, found) = giver.makes(&all);
    let mut given = Given::new(folder, found.clone());
    let id = MessageId::random();
    giver.offers("web", id, sent(&found)).await;
    let giving = giver.is_asked().await;
    assert!(!giver.gives(giving, &mut given, 2).await);
    let giving = giver.is_asked().await;
    process.writes_at_most(Some(12 * MIB));
    assert!(!giver.gives(giving, &mut given, usize::MAX).await);
    assert_eq!(giver.hears().await, refused(id, NO_ROOM));
    assert!(computer.half(&giver.key(), id).exists());
    assert!(!computer.arrived(id).exists());
    // One without files needs little.
    let plain = MessageId::random();
    giver.offers("web", plain, Vec::new()).await;
    assert_eq!(giver.hears().await, Frame::Accepted { id: plain });

    process.writes_at_most(None);
    sleep(REST).await;
    let before = giver.given;
    giver.offers("web", id, sent(&found)).await;
    let giving = giver.is_asked().await;
    assert!(giver.gives(giving, &mut given, usize::MAX).await);
    assert_eq!(giver.hears().await, Frame::Accepted { id });
    // The last piece of a file comes first, so of these sixteen only the three before it are missing.
    assert_eq!(giver.given - before, 3, "only what is missing");
    assert!(tree(&computer.arrived(id)) == as_made(&all));
    assert_eq!(inbox(&mut web).await.len(), 2);
}

/// The files are in their place, and the store cannot keep the message.
#[tokio::test]
#[cfg_attr(not(target_os = "linux"), ignore = "it needs prlimit")]
async fn a_message_that_the_store_cannot_keep_comes_again_without_a_second_fetch() {
    let (computer, process, mut giver) = a_process().await;
    let mut web = computer.session("web").await;
    let all = [("a", bytes(1000))];
    let (folder, found) = giver.makes(&all);
    let mut given = Given::new(folder, found.clone());
    let id = MessageId::random();
    giver.offers("web", id, sent(&found)).await;
    let giving = giver.is_asked().await;
    // Enough for the file, and not for the database.
    process.writes_at_most(Some(2000));
    assert!(giver.gives(giving, &mut given, usize::MAX).await);
    soon("its files have their place", || {
        computer.arrived(id).exists()
    })
    .await;
    // It says nothing of the message, and ends the link.
    let left = async {
        while let Ok(frame) = giver.connection.as_mut().unwrap().receive().await {
            assert!(
                !matches!(frame, Frame::Accepted { .. } | Frame::Refused { .. }),
                "{frame:?}"
            );
        }
    };
    timeout(LONG, left).await.expect("the link stays");

    process.writes_at_most(None);
    giver.until_connected().await;
    giver.offers("web", id, sent(&found)).await;
    assert_eq!(giver.hears().await, Frame::Accepted { id });
    assert_eq!(giver.given, 1, "it is fetched again");
    assert!(tree(&computer.arrived(id)) == as_made(&all));
    assert_eq!(inbox(&mut web).await.len(), 1);
}

/// Neither machine has a file in its memory, and of sixteen messages with files at once it is no different.
#[tokio::test]
#[cfg_attr(not(target_os = "linux"), ignore = "it needs /proc")]
async fn files_need_little_memory_on_both_sides() {
    let mut desk = Computer::new("").await;
    let mut laptop = Computer::new("").await;
    desk.pairs_with(&laptop).await;
    desk.stop().await;
    laptop.stop().await;
    let nodes = [Process::start(&desk).await, Process::start(&laptop).await];
    let (mut api, mut web) = (desk.session("api").await, laptop.session("web").await);
    desk.writes(&[("small", b"one".to_vec())]);
    let first = MessageId::random();
    sends(&mut api, &desk.send(&[("web@laptop", first)])).await;
    until_there(&mut web, first).await;
    let before = nodes.each_ref().map(Process::memory);
    desk.writes(&[("large", bytes(256 * MIB))]);
    let ids = [(); 16].map(|()| MessageId::random());
    for id in ids {
        let paths = match id == ids[0] {
            true => ["large"],
            false => ["small"],
        };
        sends(&mut api, &desk.send_these(&[("web@laptop", id)], &paths)).await;
    }
    for id in ids {
        until_there(&mut web, id).await;
    }
    let after = nodes.each_ref().map(Process::memory);
    let more = [0, 1].map(|it| (after[it] - before[it]) / 1024);
    assert!(more.iter().all(|it| *it < 64), "{more:?} MiB more");
}
