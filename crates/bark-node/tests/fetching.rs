//! Files that come from another machine. That one only does as the test says.

use std::collections::BTreeMap;
use std::fs;
use std::net::{SocketAddr, UdpSocket};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use bark_files::{Folder, Found, Given, Limits, Received, Rules};
use bark_link::{Connection, Event, Giving, Keeper, LinkKey, LinkSecret, No};
use bark_node::{Acked, Client, Folders, Node, Page, Reply, Request, Waiting};
use bark_proto::{
    Draft, Frame, MachineKey, Message, MessageId, Refusal, SentFile, SigningKey, Text,
};
use bark_testkit::network::own_address;
use bark_testkit::wait::{DEADLINE, INTERVAL, LONG};
use tempfile::TempDir;
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use tokio::time::{sleep, timeout};

const MIB: usize = 1024 * 1024;
/// Nothing more happens after this long.
const QUIET: Duration = Duration::from_millis(500);
const MINUTE: Duration = Duration::from_secs(60);

// A machine that speaks `bark/4` knows no other words.
const ONE_AT_A_TIME: Refusal = Refusal::MailboxFull;
const NO_ROOM: Refusal = Refusal::MailboxFull;
const BAD_FILES: Refusal = Refusal::TooLarge;

/// The machine that takes the files.
struct Computer {
    _root: TempDir,
    folders: Folders,
    at: SocketAddr,
    node: Option<(oneshot::Sender<()>, JoinHandle<()>)>,
}

impl Computer {
    async fn new(config: &str) -> Self {
        let root = tempfile::tempdir().unwrap();
        let folders = Folders {
            config: root.path().join("config"),
            data: root.path().join("data"),
            runtime: root.path().join("run"),
        };
        folders.prepare().unwrap();
        let mut computer = Self {
            _root: root,
            folders,
            at: own_address(),
            node: None,
        };
        computer.configure(config);
        computer.start().await;
        computer
    }

    fn configure(&self, more: &str) {
        let free = match more.contains("files_leave_free") {
            true => "",
            false => "files_leave_free = 0\n",
        };
        let config = format!("listen = \"{}\"\n{free}{more}\n", self.at);
        fs::write(self.folders.config.join("config.toml"), config).unwrap();
    }

    async fn start(&mut self) {
        let node = Node::start(&self.folders, None).await.unwrap();
        let node = node.settled_after(Duration::ZERO, Duration::ZERO);
        let (stop, stopped) = oneshot::channel();
        let runs = tokio::spawn(node.run(async { drop(stopped.await) }));
        self.node = Some((stop, runs));
    }

    async fn stop(&mut self) {
        let (stop, runs) = self.node.take().unwrap();
        drop(stop);
        timeout(DEADLINE, runs).await.unwrap().unwrap();
        until_free(self.at).await;
    }

    async fn client(&self) -> Client {
        Client::connect(&self.folders).await.unwrap()
    }

    async fn session(&self, name: &str) -> Client {
        let mut client = self.client().await;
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
        let entered = ask(&mut client, request).await;
        assert_eq!(entered, Reply::Entered(name.parse().unwrap()));
        client
    }

    fn arrived(&self, id: MessageId) -> PathBuf {
        self.folders.data.join("files").join(id.to_string())
    }

    fn half(&self, by: &MachineKey, id: MessageId) -> PathBuf {
        let half = self.folders.data.join("half").join(by.to_string());
        half.join(id.to_string())
    }

    async fn nothing_stays(&self) {
        let data = &self.folders.data;
        let none = || tree(&data.join("files")).is_empty() && tree(&data.join("half")).is_empty();
        soon("nothing stays", none).await;
    }
}

async fn ask(client: &mut Client, request: Request) -> Reply {
    let answer = timeout(LONG, client.ask(&request)).await;
    answer.expect("no answer").unwrap()
}

async fn until_free(port: SocketAddr) {
    soon("it is free", || UdpSocket::bind(port).is_ok()).await;
}

async fn soon(what: &str, mut is_so: impl FnMut() -> bool) {
    let waits = async {
        while !is_so() {
            sleep(INTERVAL).await;
        }
    };
    timeout(DEADLINE, waits).await.expect(what);
}

/// What lies below a folder, and in which files.
fn tree(folder: &Path) -> BTreeMap<String, Vec<u8>> {
    fn walk(folder: &Path, root: &Path, all: &mut BTreeMap<String, Vec<u8>>) {
        for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
            let path = entry.path();
            match path.is_dir() {
                true => walk(&path, root, all),
                false => {
                    let name = path.strip_prefix(root).unwrap().to_str().unwrap();
                    all.insert(name.into(), fs::read(&path).unwrap_or_default());
                }
            }
        }
    }
    let mut all = BTreeMap::new();
    walk(folder, folder, &mut all);
    all
}

async fn inbox(client: &mut Client) -> Vec<Waiting> {
    match ask(client, Request::Inbox { after: 0 }).await {
        Reply::Inbox {
            page: Page { messages, .. },
            ..
        } => messages,
        other => panic!("{other:?}"),
    }
}

async fn ack(client: &mut Client, id: MessageId) {
    // Only what was listed can be acknowledged.
    inbox(client).await;
    let acked = ask(client, Request::Ack(vec![id])).await;
    assert_eq!(acked, Reply::Acked(vec![Acked::Now]));
}

/// The machine that has the files.
struct Giver {
    work: TempDir,
    secret: LinkSecret,
    at: SocketAddr,
    keeper: Option<Keeper>,
    connection: Option<Connection>,
    signs: SigningKey,
    /// The other one.
    node: MachineKey,
    link: (LinkKey, SocketAddr),
    /// How many pieces have left.
    given: usize,
}

/// What a giver sees next.
enum Seen {
    Said(Frame),
    Asked(Box<Giving>),
}

impl Giver {
    async fn of(computer: &Computer, label: &str) -> Self {
        let work = tempfile::tempdir().unwrap();
        let (secret, signs) = (LinkSecret::generate(), SigningKey::generate());
        let at = own_address();
        let mut inviting = computer.client().await;
        let invite = Request::Invite(label.parse().unwrap());
        let Reply::Invited(code) = ask(&mut inviting, invite).await else {
            panic!("no code");
        };
        let code = code.as_str().parse().unwrap();
        let joined = bark_link::join(&secret, &signs, at, &code).await.unwrap();
        let partner = joined.partner();
        joined.confirm().await;
        let invited = ask(&mut inviting, Request::Invited).await;
        assert!(matches!(invited, Reply::Paired { .. }), "{invited:?}");
        until_free(at).await;
        let mut giver = Self {
            work,
            secret,
            at,
            keeper: None,
            connection: None,
            signs,
            node: partner.machine,
            link: (partner.link, partner.address),
            given: 0,
        };
        giver.connect().await;
        giver
    }

    async fn connect(&mut self) {
        let keeper = Keeper::open(&self.secret, self.at, [self.link]).await;
        self.keeper = Some(keeper.unwrap());
        self.until_connected().await;
    }

    /// The first connection may be replaced at once, if both have dialled. The one where the node answers stays.
    async fn until_connected(&mut self) {
        self.connection = None;
        let connected = async {
            loop {
                let Some(connection) = &mut self.connection else {
                    if let Event::Connected(new) =
                        self.keeper.as_mut().unwrap().next().await.unwrap()
                    {
                        self.connection = Some(new);
                    }
                    continue;
                };
                let answers = async {
                    connection.send(&Frame::Who {}).await.ok()?;
                    connection.receive().await.ok()
                };
                tokio::select! {
                    frame = answers => match frame {
                        Some(frame) => {
                            assert!(matches!(frame, Frame::Sessions { .. }), "{frame:?}");
                            break;
                        }
                        None => self.connection = None,
                    },
                    event = self.keeper.as_mut().unwrap().next() => {
                        if let Event::Connected(new) = event.unwrap() {
                            self.connection = Some(new);
                        }
                    }
                }
            }
        };
        timeout(LONG, connected).await.expect("no link");
    }

    async fn leave(&mut self) {
        self.connection = None;
        self.keeper.take().unwrap().close().await;
        until_free(self.at).await;
    }

    fn key(&self) -> MachineKey {
        self.signs.machine_key()
    }

    async fn say(&mut self, frame: Frame) {
        let connection = self.connection.as_mut().unwrap();
        connection.send(&frame).await.unwrap();
    }

    /// What comes next, whatever it is.
    async fn sees(&mut self) -> Seen {
        let seen = async {
            loop {
                let connection = self.connection.as_mut().unwrap();
                tokio::select! {
                    frame = connection.receive() => return Seen::Said(frame.unwrap()),
                    event = self.keeper.as_mut().unwrap().next() => match event.unwrap() {
                        Event::Asked(giving) => return Seen::Asked(Box::new(giving)),
                        Event::Connected(connection) => self.connection = Some(connection),
                        Event::Apart { .. } => {}
                    },
                }
            }
        };
        timeout(LONG, seen).await.expect("nothing comes")
    }

    async fn hears(&mut self) -> Frame {
        match self.sees().await {
            Seen::Said(frame) => frame,
            Seen::Asked(_) => panic!("it fetches"),
        }
    }

    async fn is_asked(&mut self) -> Giving {
        match self.sees().await {
            Seen::Asked(giving) => *giving,
            Seen::Said(frame) => panic!("{frame:?}"),
        }
    }

    async fn sees_nothing(&mut self) {
        match timeout(QUIET, self.sees()).await {
            Err(_) => {}
            Ok(Seen::Said(frame)) => panic!("{frame:?}"),
            Ok(Seen::Asked(_)) => panic!("it fetches"),
        }
    }

    /// Makes these files, and offers them as they are.
    fn makes(&self, files: &[(&str, Vec<u8>)]) -> (Folder, Vec<Found>) {
        for (name, bytes) in files {
            let path = self.work.path().join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, bytes).unwrap();
        }
        let folder = Folder::open(self.work.path(), Rules::default()).unwrap();
        let walked = folder.walk(&["."]).unwrap();
        let found = walked.files.iter().map(|seen| folder.found(seen).unwrap());
        let found = found.collect();
        (folder, found)
    }

    fn message(&self, to: &str, id: MessageId, files: Vec<SentFile>) -> Message {
        let draft = Draft {
            id,
            from: "api".parse().unwrap(),
            to: to.parse().unwrap(),
            to_machine: self.node,
            in_reply_to: None,
            depth: 0,
            broadcast: None,
            no_hurry: false,
            sent_at_ms: 0,
            content_type: None,
            text: Text::from("look"),
        };
        self.signs.sign_with_files(draft, files).into_message()
    }

    async fn offers(&mut self, to: &str, id: MessageId, files: Vec<SentFile>) {
        self.offers_for(MINUTE, to, id, files).await;
    }

    async fn offers_for(
        &mut self,
        expires_in: Duration,
        to: &str,
        id: MessageId,
        files: Vec<SentFile>,
    ) {
        let signed = Box::new(self.message(to, id, files));
        self.say(Frame::Message { expires_in, signed }).await;
    }

    /// Gives what is asked for, at most so many pieces. True once the other one has all.
    async fn gives(&mut self, mut giving: Giving, given: &mut Given, most: usize) -> bool {
        let all = async {
            let mut count = 0;
            while let Ok(run) = giving.asked().await {
                let Some(run) = run else { return true };
                for number in run.first..run.first + run.pieces {
                    if count == most {
                        return false;
                    }
                    let piece = given.piece(run.file, number).unwrap();
                    if giving.give(&piece).await.is_err() {
                        return false;
                    }
                    count += 1;
                    self.given += 1;
                }
            }
            false
        };
        timeout(LONG, all).await.expect("it takes no end")
    }
}

fn sent(found: &[Found]) -> Vec<SentFile> {
    let file = |file: &Found| SentFile {
        name: file.name.as_str().to_owned(),
        bytes: file.bytes,
        hash: file.hash.into(),
    };
    found.iter().map(file).collect()
}

/// No two pieces of it are the same.
fn bytes(length: usize) -> Vec<u8> {
    let words = (0..=length / 8).flat_map(|it| (it as u64).to_le_bytes());
    words.take(length).collect()
}

fn some() -> Vec<(&'static str, Vec<u8>)> {
    vec![
        ("a", b"one".to_vec()),
        ("docs/empty", Vec::new()),
        ("docs/large", bytes(5 * MIB + 7)),
    ]
}

fn as_made(files: &[(&str, Vec<u8>)]) -> BTreeMap<String, Vec<u8>> {
    let files = files.iter();
    files
        .map(|(name, bytes)| ((*name).to_owned(), bytes.clone()))
        .collect()
}

fn refused(id: MessageId, reason: Refusal) -> Frame {
    Frame::Refused { id, reason }
}

#[tokio::test]
async fn a_message_is_accepted_when_its_files_are_there() {
    let computer = Computer::new("").await;
    let mut giver = Giver::of(&computer, "raw").await;
    let mut web = computer.session("web").await;
    let (folder, found) = giver.makes(&some());
    let id = MessageId::random();
    giver.offers("web", id, sent(&found)).await;

    let giving = giver.is_asked().await;
    assert_eq!(giving.message(), id);
    assert_eq!(
        inbox(&mut web).await.len(),
        0,
        "it is not there before its files"
    );
    assert!(!computer.arrived(id).exists());
    let mut given = Given::new(folder, found);
    assert!(giver.gives(giving, &mut given, usize::MAX).await);

    assert_eq!(giver.hears().await, Frame::Accepted { id });
    assert_eq!(inbox(&mut web).await[0].message.id, id);
    assert!(tree(&computer.arrived(id)) == as_made(&some()));
    assert!(!computer.half(&giver.key(), id).exists(), "it is settled");
}

/// Of 1 + 6 pieces none comes twice but those that were on their way.
#[tokio::test]
async fn it_goes_on_after_each_piece_that_a_connection_ends_with() {
    let computer = Computer::new("").await;
    let mut giver = Giver::of(&computer, "raw").await;
    let _web = computer.session("web").await;
    let (folder, found) = giver.makes(&some());
    let id = MessageId::random();
    giver.offers("web", id, sent(&found)).await;
    let mut given = Given::new(folder, found);
    let mut cuts = 0;
    loop {
        let giving = giver.is_asked().await;
        // Each one brings one piece further.
        if giver.gives(giving, &mut given, 2).await {
            break;
        }
        cuts += 1;
        assert!(cuts < 8, "it does not go on");
    }
    assert!(cuts > 1);
    assert_eq!(giver.hears().await, Frame::Accepted { id });
    assert!(tree(&computer.arrived(id)) == as_made(&some()));
    assert!(giver.given <= 7 + 2 * cuts, "{} pieces", giver.given);
}

#[tokio::test]
async fn it_goes_on_after_the_node_or_the_link_was_away() {
    let mut computer = Computer::new("").await;
    let mut giver = Giver::of(&computer, "raw").await;
    let web = computer.session("web").await;
    let (folder, found) = giver.makes(&some());
    let id = MessageId::random();
    giver.offers("web", id, sent(&found)).await;
    let mut given = Given::new(folder, found.clone());
    let giving = giver.is_asked().await;
    assert!(!giver.gives(giving, &mut given, 3).await);

    drop(web);
    computer.stop().await;
    computer.start().await;
    giver.until_connected().await;
    giver.offers("web", id, sent(&found)).await;
    let giving = giver.is_asked().await;
    assert!(!giver.gives(giving, &mut given, 2).await);

    giver.leave().await;
    giver.connect().await;
    giver.offers("web", id, sent(&found)).await;
    let giving = giver.is_asked().await;
    assert!(giver.gives(giving, &mut given, usize::MAX).await);
    assert_eq!(giver.hears().await, Frame::Accepted { id });
    assert!(tree(&computer.arrived(id)) == as_made(&some()));
    assert!(giver.given <= 7 + 5, "{} pieces", giver.given);
}

#[tokio::test]
async fn what_can_never_arrive_is_refused_before_anything_is_fetched() {
    let computer = Computer::new("files_max_bytes = 1000").await;
    let mut giver = Giver::of(&computer, "raw").await;
    let _web = computer.session("web").await;
    let file = |name: &str, bytes| SentFile {
        name: name.into(),
        bytes,
        hash: [7; 32].into(),
    };
    for (to, files, reason) in [
        ("nobody", vec![file("a", 1)], Refusal::UnknownRecipient),
        ("web", vec![file("a", 1001)], Refusal::TooLarge),
        (
            "web",
            vec![file("a", 600), file("b", 600)],
            Refusal::TooLarge,
        ),
        (
            "web",
            vec![file("a", u64::MAX), file("b", 2)],
            Refusal::TooLarge,
        ),
        ("web", vec![file("../a", 1)], BAD_FILES),
        ("web", vec![file("/a", 1)], BAD_FILES),
        ("web", vec![file("a", 1), file("A", 1)], BAD_FILES),
        // The hash is not that of nothing.
        ("web", vec![file("a", 0)], BAD_FILES),
    ] {
        let id = MessageId::random();
        giver.offers(to, id, files).await;
        assert_eq!(giver.hears().await, refused(id, reason));
    }
    computer.nothing_stays().await;
}

#[tokio::test]
async fn while_files_flow_the_same_message_changes_nothing_and_another_one_waits() {
    let computer = Computer::new("").await;
    let mut giver = Giver::of(&computer, "raw").await;
    let mut web = computer.session("web").await;
    let (folder, found) = giver.makes(&some());
    let id = MessageId::random();
    giver.offers("web", id, sent(&found)).await;
    let giving = giver.is_asked().await;
    for _ in 0..10 {
        giver.offers("web", id, sent(&found)).await;
    }
    for _ in 0..3 {
        let other = MessageId::random();
        giver.offers("web", other, sent(&found)).await;
        let busy = refused(other, ONE_AT_A_TIME);
        assert_eq!(giver.hears().await, busy);
    }
    // One without files goes on.
    let plain = MessageId::random();
    let signed = Box::new(giver.message("web", plain, Vec::new()));
    let expires_in = MINUTE;
    giver.say(Frame::Message { expires_in, signed }).await;
    assert_eq!(giver.hears().await, Frame::Accepted { id: plain });

    let mut given = Given::new(folder, found.clone());
    assert!(giver.gives(giving, &mut given, usize::MAX).await);
    assert_eq!(giver.hears().await, Frame::Accepted { id });
    giver.sees_nothing().await;
    // Once it is there, it is known.
    giver.offers("web", id, sent(&found)).await;
    assert_eq!(giver.hears().await, Frame::Accepted { id });
    assert_eq!(inbox(&mut web).await.len(), 2);
    assert_eq!(giver.given, 7);
}

/// The first time it is asked for once more.
#[tokio::test]
async fn pieces_that_do_not_fit_end_the_message_for_good() {
    let computer = Computer::new("").await;
    let mut giver = Giver::of(&computer, "raw").await;
    let mut web = computer.session("web").await;
    let (_, found) = giver.makes(&[("a", bytes(1000))]);
    let id = MessageId::random();
    giver.offers("web", id, sent(&found)).await;
    let mut giving = giver.is_asked().await;
    for _ in 0..2 {
        assert_eq!(giving.asked().await.unwrap().unwrap().file, 0);
        giving.give(&[1; 1000]).await.unwrap();
    }
    assert_eq!(giver.hears().await, refused(id, BAD_FILES));
    computer.nothing_stays().await;
    assert_eq!(inbox(&mut web).await.len(), 0);
}

#[tokio::test]
async fn when_the_other_machine_ends_it_nothing_half_stays() {
    let computer = Computer::new("").await;
    let mut giver = Giver::of(&computer, "raw").await;
    let _web = computer.session("web").await;
    let (folder, found) = giver.makes(&some());
    let mut given = Given::new(folder, found.clone());
    for no in [No::Changed, No::Over, No::NotForYou] {
        let id = MessageId::random();
        giver.offers("web", id, sent(&found)).await;
        let giving = giver.is_asked().await;
        assert!(!giver.gives(giving, &mut given, 2).await);
        let giving = giver.is_asked().await;
        assert!(computer.half(&giver.key(), id).exists());
        giving.no(no).await;
        computer.nothing_stays().await;
        giver.sees_nothing().await;
    }
}

/// Also with a machine that says nothing.
#[tokio::test]
async fn when_the_time_of_a_message_ends_its_files_and_its_connection_go() {
    let computer = Computer::new("").await;
    let mut giver = Giver::of(&computer, "raw").await;
    let _web = computer.session("web").await;
    let (_, found) = giver.makes(&some());
    let id = MessageId::random();
    let short = Duration::from_secs(2);
    giver.offers_for(short, "web", id, sent(&found)).await;
    let mut giving = giver.is_asked().await;
    let ended = async { while let Ok(Some(_)) = giving.asked().await {} };
    timeout(DEADLINE, ended).await.expect("it stays open");
    computer.nothing_stays().await;
    giver.sees_nothing().await;
}

#[tokio::test]
async fn a_mailbox_that_fills_meanwhile_costs_no_second_fetch() {
    let computer = Computer::new("mailbox_max_messages = 2").await;
    let mut giver = Giver::of(&computer, "raw").await;
    let mut web = computer.session("web").await;
    let (folder, found) = giver.makes(&some());
    let id = MessageId::random();
    giver.offers("web", id, sent(&found)).await;
    let giving = giver.is_asked().await;
    let plain = MessageId::random();
    let signed = Box::new(giver.message("web", plain, Vec::new()));
    let expires_in = MINUTE;
    giver.say(Frame::Message { expires_in, signed }).await;
    assert_eq!(giver.hears().await, Frame::Accepted { id: plain });

    let mut given = Given::new(folder, found.clone());
    assert!(giver.gives(giving, &mut given, usize::MAX).await);
    assert_eq!(giver.hears().await, refused(id, Refusal::MailboxFull));
    assert!(!computer.arrived(id).exists());
    giver.offers("web", id, sent(&found)).await;
    assert_eq!(giver.hears().await, refused(id, Refusal::MailboxFull));

    ack(&mut web, plain).await;
    // The receipt of that.
    assert!(matches!(giver.hears().await, Frame::Receipt { .. }));
    giver.offers("web", id, sent(&found)).await;
    let Seen::Said(frame) = giver.sees().await else {
        panic!("it fetches again");
    };
    assert_eq!(frame, Frame::Accepted { id });
    assert!(tree(&computer.arrived(id)) == as_made(&some()));
}

/// Files that wait, files whose message has ended, and half ones.
#[tokio::test]
async fn all_that_is_kept_from_one_machine_has_a_limit() {
    let computer = Computer::new("files_from_a_machine = 2500").await;
    let mut giver = Giver::of(&computer, "raw").await;
    let mut web = computer.session("web").await;
    let (folder, found) = giver.makes(&[("a", bytes(1000))]);
    let mut given = Given::new(folder, found.clone());
    for ends in [true, false] {
        let id = MessageId::random();
        giver.offers("web", id, sent(&found)).await;
        let giving = giver.is_asked().await;
        assert!(giver.gives(giving, &mut given, usize::MAX).await);
        assert_eq!(giver.hears().await, Frame::Accepted { id });
        if ends {
            ack(&mut web, id).await;
            assert!(matches!(giver.hears().await, Frame::Receipt { .. }));
        }
    }
    let id = MessageId::random();
    giver.offers("web", id, sent(&found)).await;
    assert_eq!(giver.hears().await, refused(id, NO_ROOM));

    // Another machine has its own.
    let mut other = Giver::of(&computer, "other").await;
    let (folder, found) = other.makes(&[("a", bytes(1000))]);
    other.offers("web", id, sent(&found)).await;
    let giving = other.is_asked().await;
    let mut given = Given::new(folder, found);
    assert!(other.gives(giving, &mut given, usize::MAX).await);
    assert_eq!(other.hears().await, Frame::Accepted { id });
}

#[tokio::test]
async fn without_room_on_the_disk_it_is_tried_again() {
    let computer = Computer::new("files_leave_free = 9000000000000000000").await;
    let mut giver = Giver::of(&computer, "raw").await;
    let _web = computer.session("web").await;
    let (_, found) = giver.makes(&some());
    let id = MessageId::random();
    for _ in 0..2 {
        giver.offers("web", id, sent(&found)).await;
        assert_eq!(giver.hears().await, refused(id, NO_ROOM));
    }
    computer.nothing_stays().await;
}

/// The disk has room for one of them, but not for both.
#[tokio::test]
async fn two_machines_do_not_get_the_same_room() {
    let room = {
        let at = rustix::fs::statvfs(std::env::temp_dir()).unwrap();
        at.f_bavail * at.f_frsize
    };
    let size = 256 * MIB as u64;
    // Other programs may use some of it meanwhile.
    let free = room.saturating_sub(size + size / 2);
    let computer = Computer::new(&format!("files_leave_free = {free}")).await;
    let mut one = Giver::of(&computer, "one").await;
    let mut other = Giver::of(&computer, "other").await;
    let _web = computer.session("web").await;
    let large = || {
        vec![SentFile {
            name: "a".into(),
            bytes: size,
            hash: [7; 32].into(),
        }]
    };
    one.offers("web", MessageId::random(), large()).await;
    let giving = one.is_asked().await;
    let id = MessageId::random();
    other.offers("web", id, large()).await;
    assert_eq!(other.hears().await, refused(id, NO_ROOM));
    drop(giving);
}

#[tokio::test]
async fn what_is_half_of_a_machine_goes_with_its_pairing() {
    let computer = Computer::new("").await;
    let mut giver = Giver::of(&computer, "raw").await;
    let _web = computer.session("web").await;
    let (folder, found) = giver.makes(&some());
    let id = MessageId::random();
    giver.offers("web", id, sent(&found)).await;
    let giving = giver.is_asked().await;
    let mut given = Given::new(folder, found);
    assert!(!giver.gives(giving, &mut given, 2).await);
    soon("it is half", || computer.half(&giver.key(), id).exists()).await;
    let unpair = Request::Unpair("raw".parse().unwrap());
    ask(&mut computer.client().await, unpair).await;
    computer.nothing_stays().await;
}

/// What a kill or a loss of power leaves, at each step of the end.
#[tokio::test]
async fn a_start_puts_right_what_a_kill_left() {
    for is_placed in [true, false] {
        for is_kept in [true, false] {
            let mut computer = Computer::new("").await;
            let mut giver = Giver::of(&computer, "raw").await;
            let web = computer.session("web").await;
            let (folder, found) = giver.makes(&some());
            let id = MessageId::random();
            let mut given = Given::new(folder, found.clone());
            if is_kept {
                giver.offers("web", id, sent(&found)).await;
                let giving = giver.is_asked().await;
                assert!(giver.gives(giving, &mut given, usize::MAX).await);
                assert_eq!(giver.hears().await, Frame::Accepted { id });
            }
            drop(web);
            computer.stop().await;
            if is_kept {
                fs::remove_dir_all(computer.arrived(id)).unwrap();
            }
            takes(&computer, &giver.key(), id, &found, &mut given, is_placed);
            computer.start().await;
            giver.until_connected().await;

            let before = giver.given;
            giver.offers("web", id, sent(&found)).await;
            assert_eq!(giver.hears().await, Frame::Accepted { id });
            assert_eq!(giver.given, before, "nothing is fetched again");
            let mut web = computer.session("web").await;
            assert_eq!(inbox(&mut web).await.len(), 1);
            assert!(tree(&computer.arrived(id)) == as_made(&some()));
            let half = computer.half(&giver.key(), id);
            soon("it is settled", || !half.exists()).await;
        }
    }
}

/// All of it is there, and the node was killed before it settled that.
fn takes(
    computer: &Computer,
    from: &MachineKey,
    id: MessageId,
    found: &[Found],
    given: &mut Given,
    is_placed: bool,
) {
    let data = &computer.folders.data;
    let received = Received::open(&data.join("files"), &data.join("half")).unwrap();
    let until = SystemTime::now() + MINUTE;
    let limits = Limits::default();
    let fetch = received.fetch(from, &id, found.to_vec(), &limits, 0, until);
    let mut fetch = fetch.unwrap();
    while let bark_files::Next::Ask(run) = fetch.next() {
        for number in run.first..run.first + run.pieces {
            let piece = given.piece(run.file, number).unwrap();
            fetch.put(run.file, number, &piece).unwrap();
        }
    }
    let whole = fetch.whole().unwrap();
    if is_placed {
        whole.place().unwrap();
    }
}

#[tokio::test]
async fn half_files_whose_time_is_over_go_at_a_start() {
    let mut computer = Computer::new("").await;
    let giver = Giver::of(&computer, "raw").await;
    computer.stop().await;
    let (_, found) = giver.makes(&some());
    let data = &computer.folders.data;
    let received = Received::open(&data.join("files"), &data.join("half")).unwrap();
    let (over, goes_on) = (MessageId::random(), MessageId::random());
    for (id, until) in [
        (over, SystemTime::now() - MINUTE),
        (goes_on, SystemTime::now() + MINUTE),
    ] {
        let limits = Limits::default();
        let fetch = received.fetch(&giver.key(), &id, found.clone(), &limits, 0, until);
        drop(fetch.unwrap());
    }
    drop(received);
    computer.start().await;
    let half = |id| computer.half(&giver.key(), id);
    soon("it goes", || !half(over).exists()).await;
    assert!(half(goes_on).exists());
}
