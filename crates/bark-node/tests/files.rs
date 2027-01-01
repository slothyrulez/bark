//! Files from one session to another of the same machine.

use std::collections::HashSet;
use std::fs;
use std::io;
use std::os::unix::fs::{MetadataExt as _, symlink};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, SystemTime};

use bark_files::{FolderId, Found, Limits, Received};
use bark_node::{
    Acked, Client, Folders, FromFolder, LeftOut, Node, Outcome, Page, Reply, Request, Sent,
    Waiting, signing_key, store_key,
};
use bark_proto::{Draft, MachineKey, MessageId, SessionAddress, SessionName, Text};
use bark_store::Store;
use bark_testkit::process::LIMIT;
use bark_testkit::wait::{DEADLINE, INTERVAL};
use rustix::fs::{CWD, RenameFlags, renameat_with};
use serde::Deserialize as _;
use serde_json::Value;
use tempfile::TempDir;
use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader};
use tokio::net::UnixStream;
use tokio::runtime::Builder;
use tokio::sync::oneshot;
use tokio::time::{Instant, sleep, timeout};

const DAY: Duration = Duration::from_secs(24 * 60 * 60);

/// A node, and the folder of a project beside its own ones.
struct Place {
    root: TempDir,
    folders: Folders,
}

struct Running {
    folders: Folders,
    stop: Option<oneshot::Sender<()>>,
    thread: Option<JoinHandle<()>>,
}

impl Place {
    fn new(config: &str) -> Self {
        let root = tempfile::tempdir().unwrap();
        let folders = Folders {
            config: root.path().join("config"),
            data: root.path().join("data"),
            runtime: root.path().join("run"),
        };
        folders.prepare().unwrap();
        // What the disk of a test machine has left is not what is tested.
        let config = match config.contains("files_leave_free") {
            true => config.to_owned(),
            false => format!("{config}\nfiles_leave_free = 0\n"),
        };
        fs::write(folders.config.join("config.toml"), config).unwrap();
        let place = Self { root, folders };
        for (name, text) in [
            ("a", "one"),
            ("docs/b", "two"),
            ("docs/deep/c", ""),
            ("docs/.env", "secret"),
        ] {
            place.write(name, text);
        }
        place
    }

    fn work(&self) -> PathBuf {
        self.root.path().join("work")
    }

    fn write(&self, name: &str, text: &str) {
        let path = self.work().join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    fn start(&self) -> Running {
        self.start_after(Duration::ZERO)
    }

    /// With a clock that is ahead.
    fn start_after(&self, ahead: Duration) -> Running {
        self.start_with(ahead, || {})
    }

    /// Does this once the node has started, before it runs.
    fn start_with(&self, ahead: Duration, then: impl FnOnce() + Send + 'static) -> Running {
        let (stop, stopped) = oneshot::channel();
        let (ready, is_ready) = std::sync::mpsc::channel();
        let its = self.folders.clone();
        let thread = std::thread::spawn(move || {
            let runtime = Builder::new_current_thread().enable_all().build().unwrap();
            runtime.block_on(async {
                let node = Node::start(&its, None).await.unwrap();
                let node = node.settled_after(Duration::ZERO, Duration::ZERO);
                let node = node.clock(move || SystemTime::now() + ahead);
                then();
                ready.send(()).unwrap();
                node.run(async { drop(stopped.await) }).await;
            });
        });
        is_ready.recv_timeout(LIMIT).expect("the node starts");
        Running {
            folders: self.folders.clone(),
            stop: Some(stop),
            thread: Some(thread),
        }
    }

    fn files(&self, paths: &[&str]) -> FromFolder {
        let is = FolderId::of(&self.work()).unwrap();
        FromFolder {
            folder: self.work().into(),
            is: Some((is.disk, is.number)),
            paths: paths.iter().map(|path| (*path).to_owned()).collect(),
        }
    }

    fn arrived(&self, id: MessageId) -> PathBuf {
        self.folders.data.join("files").join(id.to_string())
    }

    /// What lies there of any message.
    fn all(&self) -> Vec<String> {
        let mut all = tree(&self.folders.data.join("files"));
        all.extend(tree(&self.folders.data.join("half")));
        all
    }

    async fn nothing_stays(&self) {
        soon("nothing stays", || self.all().is_empty()).await;
    }

    fn received(&self) -> Received {
        let data = &self.folders.data;
        Received::open(&data.join("files"), &data.join("half")).unwrap()
    }
}

impl Running {
    async fn session(&self, name: &str) -> Client {
        let mut client = Client::connect(&self.folders).await.unwrap();
        let request = Request::Enter {
            folder: format!("/src/{name}").into(),
            before: None,
            conversation: None,
            window: None,
            agent: None,
            shares_parent: false,
            starters: None,
            is_certain: false,
        };
        let entered = client.ask(&request).await.unwrap();
        assert_eq!(
            entered,
            Reply::Entered(name.parse::<SessionName>().unwrap())
        );
        client
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        drop(self.stop.take());
        let ended = self.thread.take().unwrap().join();
        assert!(ended.is_ok() || std::thread::panicking(), "it panicked");
    }
}

/// Goes on with other futures of the test meanwhile.
async fn soon(what: &str, mut is_so: impl FnMut() -> bool) {
    let waits = async {
        while !is_so() {
            sleep(INTERVAL).await;
        }
    };
    timeout(DEADLINE, waits).await.expect(what);
}

/// The files below a folder.
fn tree(folder: &Path) -> Vec<String> {
    fn walk(folder: &Path, root: &Path, all: &mut Vec<String>) {
        for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
            let path = entry.path();
            match path.is_dir() {
                true => walk(&path, root, all),
                false => all.push(path.strip_prefix(root).unwrap().to_str().unwrap().into()),
            }
        }
    }
    let mut all = Vec::new();
    walk(folder, folder, &mut all);
    all.sort();
    all
}

fn request(to: &[(&str, MessageId)], files: FromFolder) -> Request {
    let to = to.iter().map(|(name, id)| (name.parse().unwrap(), *id));
    Request::SendFiles {
        to: to.collect::<Vec<(SessionAddress, MessageId)>>(),
        text: Text::from("here they are"),
        content_type: None,
        in_reply_to: None,
        no_hurry: false,
        quiet: Vec::new(),
        files,
    }
}

async fn sends(client: &mut Client, request: &Request) -> (Vec<Outcome>, LeftOut) {
    match client.ask(request).await.unwrap() {
        Reply::Sent {
            outcomes, left_out, ..
        } => (outcomes, left_out.unwrap_or_default()),
        other => panic!("{other:?}"),
    }
}

async fn rejected(client: &mut Client, request: &Request) -> String {
    match client.ask(request).await.unwrap() {
        Reply::Rejected(why) => why,
        other => panic!("{other:?}"),
    }
}

async fn inbox(client: &mut Client) -> Vec<Waiting> {
    match client.ask(&Request::Inbox { after: 0 }).await.unwrap() {
        Reply::Inbox {
            page: Page { messages, .. },
            ..
        } => messages,
        other => panic!("{other:?}"),
    }
}

async fn ack(client: &mut Client, id: MessageId) {
    let acked = client.ask(&Request::Ack(vec![id])).await.unwrap();
    assert_eq!(acked, Reply::Acked(vec![Acked::Now]));
}

#[tokio::test]
async fn a_message_arrives_with_its_files() {
    let place = Place::new("");
    let node = place.start();
    let (mut api, mut web) = (node.session("api").await, node.session("web").await);
    let id = MessageId::random();
    let inside = place.work().join("a");
    let files = place.files(&["docs", inside.to_str().unwrap()]);
    let (outcomes, left_out) = sends(&mut api, &request(&[("web", id)], files)).await;
    assert_eq!(outcomes[0].state, Sent::Delivered);
    assert_eq!(
        (left_out.names.as_slice(), left_out.more),
        (&["docs/.env".into()][..], 0)
    );

    let waiting = inbox(&mut web).await;
    let message = waiting[0].message.clone().verify().unwrap().into_message();
    assert_eq!(message.text.as_str(), "here they are");
    let names: Vec<_> = message
        .files
        .iter()
        .map(|it| (it.name.as_str(), it.bytes))
        .collect();
    assert_eq!(names, [("a", 3), ("docs/b", 3), ("docs/deep/c", 0)]);
    assert_eq!(tree(&place.arrived(id)), ["a", "docs/b", "docs/deep/c"]);
    assert_eq!(fs::read(place.arrived(id).join("docs/b")).unwrap(), b"two");
    // Nothing is left of the way there.
    let half = place.folders.data.join("half");
    soon("it is settled", || tree(&half).is_empty()).await;
    assert_eq!(tree(&place.arrived(id)).len(), 3);
}

/// The client did not hear the answer, and nobody copies all of it once more.
#[tokio::test]
async fn asked_again_it_copies_nothing_again() {
    let place = Place::new("");
    let node = place.start();
    let (mut api, mut web) = (node.session("api").await, node.session("web").await);
    let id = MessageId::random();
    let request = request(&[("web", id)], place.files(&["a"]));
    sends(&mut api, &request).await;
    let number = || fs::metadata(place.arrived(id).join("a")).unwrap().ino();
    let first = number();
    fs::remove_dir_all(place.work()).unwrap();
    let (outcomes, _) = sends(&mut api, &request).await;
    assert_eq!((outcomes[0].id, outcomes[0].state), (id, Sent::Delivered));
    assert_eq!(number(), first);
    assert_eq!(inbox(&mut web).await.len(), 1);

    // Nor does another session get at them with the same id.
    let mut ops = node.session("ops").await;
    fs::create_dir(place.work()).unwrap();
    place.write("a", "other");
    let again = self::request(&[("web", id)], place.files(&["a"]));
    let why = rejected(&mut ops, &again).await;
    assert!(why.contains("id"), "{why}");
    assert_eq!(fs::read(place.arrived(id).join("a")).unwrap(), b"one");
}

#[tokio::test]
async fn only_the_folder_from_the_start_of_the_session_counts() {
    let place = Place::new("");
    let node = place.start();
    let (mut api, mut web) = (node.session("api").await, node.session("web").await);
    let other = place.root.path().join("other");
    fs::create_dir(&other).unwrap();
    fs::write(other.join("a"), "secret").unwrap();
    let files = place.files(&["a"]);
    let unknown = FromFolder {
        is: None,
        ..files.clone()
    };
    let send = |files| request(&[("web", MessageId::random())], files);
    assert!(
        rejected(&mut api, &send(unknown))
            .await
            .contains("reconnect")
    );
    fs::rename(place.work(), place.root.path().join("old")).unwrap();
    symlink(&other, place.work()).unwrap();
    let why = rejected(&mut api, &send(files)).await;
    assert!(
        why.contains("another one") && why.contains("reconnect"),
        "{why}"
    );
    assert!(inbox(&mut web).await.is_empty());
    place.nothing_stays().await;
}

/// All of it is refused before anything is read, or leaves nothing.
#[tokio::test]
async fn what_cannot_be_sent_is_refused_with_the_reason() {
    let place = Place::new("files_max_bytes = 5");
    let node = place.start();
    let (mut api, mut web) = (node.session("api").await, node.session("web").await);
    symlink("a", place.work().join("link")).unwrap();
    for (to, paths, words) in [
        ("web", &["docs/.env"][..], &["docs/.env", "dot"][..]),
        ("web", &["link"], &["link", "is a link"]),
        ("web", &["../data/bark.db"], &["not in the folder"]),
        (
            "web",
            &["gone\u{202e}\n"],
            &["gone\\u{202e}\\n", "cannot be seen"],
        ),
        ("web", &["a", "docs"], &["more than 5 bytes"]),
        ("web", &[], &["no file"]),
        ("nobody", &["a"], &["nobody"]),
        ("web@nook", &["a"], &["this machine"]),
    ] {
        let request = request(&[(to, MessageId::random())], place.files(paths));
        let why = rejected(&mut api, &request).await;
        for word in words {
            assert!(why.contains(word), "{paths:?} to {to}: {why}");
        }
        assert!(!why.contains('\u{202e}') && !why.contains('\n'));
    }
    assert!(inbox(&mut web).await.is_empty());
    place.nothing_stays().await;
}

/// A session may work in a folder above those of bark, such as with a home folder that somebody allowed.
#[tokio::test]
async fn no_folder_of_bark_is_sent() {
    let place = Place::new("");
    let node = place.start();
    let (mut api, mut web) = (node.session("api").await, node.session("web").await);
    let above = place.root.path();
    let is = FolderId::of(above).unwrap();
    for path in ["config", "data", "run", "data/bark.db", "."] {
        let files = FromFolder {
            folder: above.into(),
            is: Some((is.disk, is.number)),
            paths: vec![path.into()],
        };
        let why = rejected(&mut api, &request(&[("web", MessageId::random())], files)).await;
        assert!(why.contains("in a folder of bark"), "{path}: {why}");
    }
    assert!(inbox(&mut web).await.is_empty());
    place.nothing_stays().await;
}

/// Anybody may have made them, and an agent gets them at once.
#[tokio::test]
async fn names_that_are_left_out_are_whole_and_take_a_limited_room() {
    let place = Place::new("");
    let name = |number| format!(".{number:02}{}", "n".repeat(247));
    for number in 0..20 {
        place.write(&format!("long/{}", name(number)), "");
    }
    place.write("long/a", "");
    place.write("odd/.x\ny", "");
    place.write("odd/a", "");
    let node = place.start();
    let (mut api, _web) = (node.session("api").await, node.session("web").await);
    let mut left_out = async |folder| {
        let request = request(&[("web", MessageId::random())], place.files(&[folder]));
        sends(&mut api, &request).await.1
    };
    let long = left_out("long").await;
    let whole: Vec<_> = (0..16).map(|it| format!("long/{}", name(it))).collect();
    assert_eq!((long.names, long.more), (whole, 4));
    let odd = left_out("odd").await.names;
    assert!(
        odd[0].contains("odd/.x\\ny") && !odd[0].contains('\n'),
        "{odd:?}"
    );
}

/// An answer with files that cannot be sent must not end the question.
#[tokio::test]
async fn an_answer_ends_the_question_only_when_its_files_are_there() {
    let place = Place::new("");
    let node = place.start();
    let (mut api, mut web) = (node.session("api").await, node.session("web").await);
    let question = MessageId::random();
    sends(
        &mut web,
        &request(&[("api", question)], place.files(&["a"])),
    )
    .await;
    assert_eq!(inbox(&mut api).await.len(), 1);
    let answer = |path| {
        let mut answer = request(&[("web", MessageId::random())], place.files(&[path]));
        if let Request::SendFiles { in_reply_to, .. } = &mut answer {
            *in_reply_to = Some(question);
        }
        answer
    };
    rejected(&mut api, &answer("gone")).await;
    assert_eq!(inbox(&mut api).await.len(), 1);
    match api.ask(&answer("docs")).await.unwrap() {
        Reply::Sent { answered, .. } => assert_eq!(answered, Some(Acked::Now)),
        other => panic!("{other:?}"),
    }
    assert!(inbox(&mut api).await.is_empty());
    assert_eq!(inbox(&mut web).await[0].message.in_reply_to, Some(question));
}

#[tokio::test]
async fn each_of_a_list_gets_its_own_copy() {
    let place = Place::new("");
    let node = place.start();
    let mut api = node.session("api").await;
    let (mut web, mut ops) = (node.session("web").await, node.session("ops").await);
    let ids = [0; 4].map(|_| MessageId::random());
    let to = ["web", "nobody", "ops", "web"].map(str::to_owned);
    let to: Vec<_> = to.iter().map(String::as_str).zip(ids).collect();
    let mut request = request(&to, place.files(&["a"]));
    let Request::SendFiles { quiet, .. } = &mut request else {
        unreachable!()
    };
    *quiet = vec![ids[2], ids[3]];
    let (outcomes, _) = sends(&mut api, &request).await;
    let states: Vec<_> = outcomes.iter().map(|it| it.state).collect();
    let (there, refused) = (Sent::Delivered, Sent::Refused);
    assert_eq!(states, [there, refused, there, there]);
    assert_eq!(outcomes[0].id, outcomes[3].id, "one mailbox gets one copy");
    for (client, id, is_quiet) in [(&mut web, ids[0], false), (&mut ops, ids[2], true)] {
        let message = &inbox(client).await[0].message;
        assert_eq!((message.id, message.no_hurry), (id, is_quiet));
        assert_eq!(tree(&place.arrived(id)), ["a"]);
    }
    // What was copied for the others is gone.
    let half = place.folders.data.join("half");
    soon("only two stay", || {
        tree(&half).is_empty() && tree(&place.folders.data.join("files")).len() == 2
    })
    .await;
    // They do not share it.
    fs::write(place.arrived(ids[0]).join("a"), "changed").unwrap();
    assert_eq!(fs::read(place.arrived(ids[2]).join("a")).unwrap(), b"one");
}

/// Its length is only a claim, so no byte of it is read or written. One copy would find room.
#[tokio::test]
async fn all_copies_need_room_before_the_first_is_made() {
    let place = Place::new("files_max_bytes = 9000000000000000000\nfiles_leave_free = 0");
    let node = place.start();
    let mut api = node.session("api").await;
    let _others = (node.session("web").await, node.session("ops").await);
    let disk = rustix::fs::statvfs(place.root.path()).unwrap();
    let free = disk.f_bavail * disk.f_frsize;
    let large = fs::File::create(place.work().join("large")).unwrap();
    large.set_len(free / 10 * 7).unwrap();
    let to = [("web", MessageId::random()), ("ops", MessageId::random())];
    let asked = request(&to, place.files(&["large"]));
    let why = timeout(Duration::from_secs(5), rejected(&mut api, &asked)).await;
    assert!(why.unwrap().contains("no room"));
    place.nothing_stays().await;
}

const LARGE: u64 = 300_000_000;

/// Large enough that a copy takes a while everywhere.
fn large(place: &Place) {
    let file = fs::File::create(place.work().join("large")).unwrap();
    file.set_len(LARGE).unwrap();
}

/// The bytes of the largest file below a folder.
fn largest(folder: &Path) -> u64 {
    let sizes = tree(folder).into_iter().map(|file| {
        let file = fs::metadata(folder.join(file));
        file.map_or(0, |it| it.len())
    });
    sizes.max().unwrap_or(0)
}

#[tokio::test]
async fn others_are_answered_while_files_are_copied() {
    let place = Place::new("");
    large(&place);
    let node = place.start();
    let (mut api, mut web) = (node.session("api").await, node.session("web").await);
    let request = request(&[("web", MessageId::random())], place.files(&["large"]));
    let mut sending = std::pin::pin!(sends(&mut api, &request));
    let mut answers = 0;
    loop {
        tokio::select! {
            biased;
            (outcomes, _) = &mut sending => {
                assert_eq!(outcomes[0].state, Sent::Delivered);
                break;
            }
            messages = inbox(&mut web) => {
                // The message is there when all of it is.
                for waiting in &messages {
                    let file = place.arrived(waiting.message.id).join("large");
                    assert_eq!(fs::metadata(file).unwrap().len(), LARGE);
                }
                answers += usize::from(messages.is_empty());
            }
        }
    }
    assert!(answers > 5, "{answers}");
}

/// Sends it, and hears no answer: ready when something is copied.
async fn begins(client: &mut Client, request: &Request, half: &Path) {
    let begins = soon("it begins", || !tree(half).is_empty());
    tokio::select! {
        sent = client.ask(request) => panic!("{sent:?}"),
        () = begins => {}
    }
}

#[tokio::test]
async fn who_leaves_meanwhile_has_sent_nothing() {
    let place = Place::new("");
    large(&place);
    let node = place.start();
    let (mut api, mut web) = (node.session("api").await, node.session("web").await);
    let request = request(&[("web", MessageId::random())], place.files(&["large"]));
    let half = place.folders.data.join("half");
    begins(&mut api, &request, &half).await;
    drop(api);
    let mut most = 0;
    soon("nothing stays", || {
        most = most.max(largest(&half));
        place.all().is_empty()
    })
    .await;
    assert!(most < LARGE, "it was copied to its end");
    assert!(inbox(&mut web).await.is_empty());
}

/// The same when the node ends: then the next one finds what is left.
#[tokio::test]
async fn a_node_that_ends_meanwhile_leaves_nothing() {
    let place = Place::new("");
    large(&place);
    let node = place.start();
    let (mut api, _web) = (node.session("api").await, node.session("web").await);
    let request = request(&[("web", MessageId::random())], place.files(&["large"]));
    let half = place.folders.data.join("half");
    begins(&mut api, &request, &half).await;
    drop(node);
    assert!(largest(&half) < LARGE, "it was copied to its end");
    let node = place.start();
    assert_eq!(place.all(), [""; 0]);
    assert!(inbox(&mut node.session("web").await).await.is_empty());
}

#[tokio::test]
async fn a_message_that_waits_for_room_keeps_its_files() {
    let place = Place::new("mailbox_max_messages = 1");
    let node = place.start();
    let (mut api, mut web) = (node.session("api").await, node.session("web").await);
    let ids = [0; 2].map(|_| MessageId::random());
    for (id, state) in ids.into_iter().zip([Sent::Delivered, Sent::Queued]) {
        let (outcomes, _) = sends(&mut api, &request(&[("web", id)], place.files(&["a"]))).await;
        assert_eq!(outcomes[0].state, state);
    }
    drop((node, api));
    let node = place.start();
    web = {
        drop(web);
        node.session("web").await
    };
    assert_eq!(inbox(&mut web).await[0].message.id, ids[0]);
    ack(&mut web, ids[0]).await;
    assert_eq!(inbox(&mut web).await[0].message.id, ids[1]);
    assert_eq!(fs::read(place.arrived(ids[1]).join("a")).unwrap(), b"one");
}

#[tokio::test]
async fn files_stay_seven_days_after_their_message_has_ended() {
    let place = Place::new("");
    let ids = [0; 2].map(|_| MessageId::random());
    {
        let node = place.start();
        let (mut api, mut web) = (node.session("api").await, node.session("web").await);
        for id in ids {
            sends(&mut api, &request(&[("web", id)], place.files(&["a"]))).await;
        }
        assert_eq!(inbox(&mut web).await.len(), 2);
        ack(&mut web, ids[0]).await;
    }
    let [ended, waits] = ids.map(|id| place.arrived(id).join("a"));
    let hour = Duration::from_secs(60 * 60);
    {
        let node = place.start_after(7 * DAY - hour);
        let mut web = node.session("web").await;
        // The first sweep comes at the start, and what it asks for is done before this.
        let mut api = node.session("api").await;
        let id = MessageId::random();
        sends(&mut api, &request(&[("web", id)], place.files(&["docs"]))).await;
        assert!(ended.exists() && waits.exists());
        assert_eq!(inbox(&mut web).await.len(), 2);
    }
    let _node = place.start_after(7 * DAY + hour);
    soon("the first one is deleted", || {
        !place.arrived(ids[0]).exists()
    })
    .await;
    assert!(waits.exists());
}

/// Takes the file `a` of a message, as the node does, and does not settle it.
fn makes(received: &Received, by: &MachineKey, id: &MessageId, is_placed: bool) {
    let found = Found {
        name: "a".parse().unwrap(),
        bytes: 3,
        hash: *blake3::hash(b"one").as_bytes(),
    };
    let until = SystemTime::now() + DAY;
    let files = vec![found.clone()];
    let mut taking = received
        .begin(by, id, files, &Limits::default(), 0, until)
        .unwrap();
    taking.put(&found.name, io::Cursor::new(b"one")).unwrap();
    let whole = taking.whole().unwrap();
    if is_placed {
        whole.place().unwrap();
    }
}

/// Such as when the folders could not be read at the start.
#[tokio::test]
async fn files_that_no_start_has_put_back_are_put_back_later() {
    let place = Place::new("");
    let id = MessageId::random();
    let own: MachineKey;
    {
        let node = place.start();
        let (mut api, mut web) = (node.session("api").await, node.session("web").await);
        sends(&mut api, &request(&[("web", id)], place.files(&["a"]))).await;
        own = inbox(&mut web).await[0].message.from_machine;
    }
    let received = place.received();
    let node = place.start_with(Duration::ZERO, move || {
        received.remove(&id).unwrap();
        makes(&received, &own, &id, false);
    });
    let half = place.folders.data.join("half");
    soon("it is settled", || tree(&half).is_empty()).await;
    assert_eq!(tree(&place.arrived(id)), ["a"]);
    drop(node);
}

/// Each of the states that a kill can leave.
#[tokio::test]
async fn after_a_kill_a_message_has_its_files_or_neither_is_there() {
    let place = Place::new("");
    let ids = [0; 3].map(|_| MessageId::random());
    let own: MachineKey;
    {
        let node = place.start();
        let (mut api, mut web) = (node.session("api").await, node.session("web").await);
        for id in ids {
            sends(&mut api, &request(&[("web", id)], place.files(&["a"]))).await;
        }
        own = inbox(&mut web).await[0].message.from_machine;
        ack(&mut web, ids[2]).await;
    }
    let received = place.received();
    let make = |by: &MachineKey, id: &MessageId, is_placed| makes(&received, by, id, is_placed);
    for id in ids {
        received.remove(&id).unwrap();
    }
    // Kept, and not settled. For the second one the power was lost, and its files are back.
    make(&own, &ids[0], true);
    make(&own, &ids[1], false);
    // It had ended by then.
    make(&own, &ids[2], true);
    // Never kept, in its place and before.
    let never = [0; 2].map(|_| MessageId::random());
    make(&own, &never[0], true);
    make(&own, &never[1], false);
    // From another machine: that one goes on with it.
    let other = bark_proto::SigningKey::from_bytes(&[2; 32]).machine_key();
    let theirs = [0; 2].map(|_| MessageId::random());
    make(&other, &theirs[0], false);
    make(&other, &theirs[1], true);
    // Nobody knows it any more, so it goes with the first sweep.
    let old = MessageId::random();
    make(&own, &old, true);
    received.settled(&own, &old).unwrap();

    let node = place.start();
    for id in ids {
        assert_eq!(tree(&place.arrived(id)), ["a"]);
    }
    for id in never {
        assert!(!place.arrived(id).exists());
    }
    soon("the first sweep", || !place.arrived(old).exists()).await;
    let halves = received.halves().unwrap().into_iter();
    let halves: HashSet<_> = halves.map(|it| (it.from, it.id)).collect();
    assert_eq!(halves, theirs.map(|it| (other, it)).into());
    assert_eq!(tree(&place.arrived(theirs[1])), ["a"]);
    assert_eq!(inbox(&mut node.session("web").await).await.len(), 2);
}

/// The signature of its author would cover files that do not come along.
#[tokio::test]
async fn a_message_with_files_is_not_forwarded() {
    let place = Place::new("");
    let node = place.start();
    let (mut api, mut web) = (node.session("api").await, node.session("web").await);
    let id = MessageId::random();
    sends(&mut api, &request(&[("web", id)], place.files(&["a"]))).await;
    inbox(&mut web).await;
    let forward = Request::Send {
        to: vec![("api".parse().unwrap(), MessageId::random())],
        text: Text::from("look"),
        content_type: None,
        in_reply_to: None,
        forward: Some(id),
        no_hurry: false,
        quiet: Vec::new(),
    };
    let why = rejected(&mut web, &forward).await;
    assert!(why.contains("has files"), "{why}");
    assert_eq!(inbox(&mut web).await.len(), 1);
}

/// It goes on without them: messages are more than files.
#[tokio::test]
async fn a_node_without_a_place_for_files_still_passes_messages() {
    let place = Place::new("");
    fs::write(place.folders.data.join("files"), "").unwrap();
    let node = place.start();
    let (mut api, mut web) = (node.session("api").await, node.session("web").await);
    let asked = request(&[("web", MessageId::random())], place.files(&["a"]));
    let why = rejected(&mut api, &asked).await;
    assert!(why.contains("no place for files"), "{why}");
    let send = Request::Send {
        to: vec![("web".parse().unwrap(), MessageId::random())],
        text: Text::from("hello"),
        content_type: None,
        in_reply_to: None,
        forward: None,
        no_hurry: false,
        quiet: Vec::new(),
    };
    assert!(matches!(api.ask(&send).await.unwrap(), Reply::Sent { .. }));
    assert_eq!(inbox(&mut web).await.len(), 1);
}

/// A message as 0.3.0 reads it. The tools of a session stay the old ones after an update, until it starts again.
mod v0_3_0 {
    use bark_proto::{Broadcast, ContentType, MachineKey, MessageId, SessionName, Signature, Text};
    use serde::Deserialize;

    #[derive(Debug, Deserialize)]
    pub struct Waiting {
        pub position: i64,
        pub message: Message,
        pub seen: bool,
    }

    #[derive(Debug, Deserialize)]
    #[serde(deny_unknown_fields)]
    #[allow(dead_code, reason = "it only has to be read")]
    pub struct Message {
        pub id: MessageId,
        pub from: SessionName,
        pub from_machine: MachineKey,
        pub to: SessionName,
        pub to_machine: MachineKey,
        pub in_reply_to: Option<MessageId>,
        #[serde(default)]
        pub depth: u32,
        pub broadcast: Option<Broadcast>,
        #[serde(default)]
        pub no_hurry: bool,
        pub sent_at_ms: u64,
        pub content_type: Option<ContentType>,
        pub text: Text,
        pub signature: Signature,
        #[serde(default)]
        pub forward: Option<Box<Message>>,
    }
}

/// It leaves out what it cannot read and shows the others, by the position. A message with files must be one that it
/// cannot read: shown without them, its agent would answer to something that it does not see. Nor can it check a signature
/// that says which mailbox wrote it.
#[tokio::test]
async fn a_session_with_the_tools_of_0_3_0_reads_only_what_waits_from_before() {
    let place = Place::new("");
    drop(place.start());
    {
        // As that node wrote them.
        let machine = signing_key(&place.folders, None).unwrap();
        let key = store_key(&place.folders, None).unwrap();
        let mut store = Store::open(&place.folders.database(), &key).await.unwrap();
        store.enter(Path::new("/src/web"), None).await.unwrap();
        for text in ["before", "after"] {
            let message = machine.sign(Draft {
                id: MessageId::random().for_older(),
                from: "api".parse().unwrap(),
                from_id: None,
                to: "web".parse().unwrap(),
                to_machine: machine.machine_key(),
                in_reply_to: None,
                depth: 0,
                broadcast: None,
                no_hurry: false,
                sent_at_ms: 1_700_000_000_000,
                content_type: None,
                text: text.into(),
            });
            let limits = bark_store::Limits {
                message_bytes: 100,
                mailbox_messages: 10,
            };
            let own = machine.machine_key();
            let handed = store
                .receive(&own, &own, &message, DAY * 30, &limits)
                .await
                .unwrap();
            assert_eq!(handed, bark_store::Received::Accepted);
        }
        store.close().await.unwrap();
    }
    let node = place.start();
    let (mut api, web) = (node.session("api").await, node.session("web").await);
    let plain = |text: &str| Request::Send {
        to: vec![("web".parse().unwrap(), MessageId::random())],
        text: Text::from(text),
        content_type: None,
        in_reply_to: None,
        forward: None,
        no_hurry: false,
        quiet: Vec::new(),
    };
    let files = place.files(&["a"]);
    sends(&mut api, &request(&[("web", MessageId::random())], files)).await;
    api.ask(&plain("new")).await.unwrap();
    drop(web);

    // Its words on the way to the node are the same as before.
    let mut web = BufReader::new(UnixStream::connect(place.folders.socket()).await.unwrap());
    let enter = r#"{"enter":{"folder":{"Unix":[47,115,114,99,47,119,101,98]},"before":"web"}}"#;
    let inbox = r#"{"inbox":{"after":0}}"#;
    let mut said = Vec::new();
    for line in [enter, inbox] {
        web.write_all(format!("{line}\n").as_bytes()).await.unwrap();
        let mut reply = String::new();
        web.read_line(&mut reply).await.unwrap();
        said.push(serde_json::from_str::<Value>(&reply).unwrap());
    }
    assert_eq!(said[0], serde_json::json!({"entered": "web"}));
    let messages = said[1].pointer("/inbox/page/messages").unwrap();
    let read: Vec<_> = messages
        .as_array()
        .unwrap()
        .iter()
        .map(|it| {
            assert!(it["position"].is_i64());
            v0_3_0::Waiting::deserialize(it)
        })
        .collect();
    let texts: Vec<_> = read
        .iter()
        .map(|it| it.as_ref().ok().map(|it| it.message.text.as_str()))
        .collect();
    assert_eq!(texts, [Some("before"), Some("after"), None, None]);
    let shown: Vec<_> = read.iter().flatten().collect();
    assert!(shown[0].position < shown[1].position && !shown[0].seen);
}

/// Somebody swaps a folder, a file or the whole folder of the session for others all the time: nothing from outside of
/// it goes along, and nothing stays of what is refused.
#[tokio::test]
#[ignore = "it takes 20 s"]
async fn nothing_from_outside_goes_along_whatever_is_swapped() {
    let place = Place::new("");
    let root = place.root.path().to_owned();
    let (work, outside) = (place.work(), root.join("outside"));
    fs::create_dir_all(outside.join("work/x")).unwrap();
    for name in ["s", "f", "work/x/s", "work/f"] {
        fs::write(outside.join(name), "SECRET").unwrap();
    }
    place.write("x/s", "public");
    place.write("f", "public");
    symlink(&outside, root.join("x-link")).unwrap();
    symlink(outside.join("f"), root.join("f-link")).unwrap();
    let node = place.start();
    let (mut api, mut web) = (node.session("api").await, node.session("web").await);
    let files = place.files(&["x", "f"]);
    for (one, other) in [
        (work.join("x"), root.join("x-link")),
        (work.join("f"), root.join("f-link")),
        (work.clone(), outside.join("work")),
    ] {
        let stop = Arc::new(AtomicBool::new(false));
        let swaps = std::thread::spawn({
            let stop = Arc::clone(&stop);
            move || {
                let swap = || renameat_with(CWD, &one, CWD, &other, RenameFlags::EXCHANGE);
                let mut number = 0_u64;
                // An even number of times, so that all is as before.
                while !stop.load(Ordering::Relaxed) || !number.is_multiple_of(2) {
                    swap().unwrap();
                    number += 1;
                    if number.is_multiple_of(7) {
                        std::thread::sleep(Duration::from_micros(number % 300));
                    }
                }
            }
        });
        let (mut sent, mut refused) = (0, 0);
        let until = Instant::now() + Duration::from_secs(6);
        while Instant::now() < until {
            let id = MessageId::random();
            let asked = request(&[("web", id)], files.clone());
            match api.ask(&asked).await.unwrap() {
                Reply::Sent { .. } => {
                    sent += 1;
                    for name in tree(&place.arrived(id)) {
                        let text = fs::read(place.arrived(id).join(&name)).unwrap();
                        assert_eq!(text, b"public", "{name}");
                    }
                    assert_eq!(inbox(&mut web).await.len(), 1);
                    ack(&mut web, id).await;
                    fs::remove_dir_all(place.arrived(id)).unwrap();
                }
                Reply::Rejected(_) => refused += 1,
                other => panic!("{other:?}"),
            }
        }
        stop.store(true, Ordering::Relaxed);
        swaps.join().unwrap();
        println!("sent {sent}, refused {refused}");
        assert!(sent > 0 && refused > 0, "sent {sent}, refused {refused}");
    }
    place.nothing_stays().await;
}
