//! A node, and another machine that only does as the test says.

#![allow(dead_code)] // Not every test needs all of it.

use std::collections::BTreeMap;
use std::fs;
use std::net::{SocketAddr, UdpSocket};
use std::path::{Path, PathBuf};
use std::time::Duration;

use bark_files::{Folder, FolderId, Found, Given, Rules};
use bark_link::{Connection, Event, Giving, Keeper, LinkKey, LinkSecret};
use bark_node::{
    Acked, Client, Folders, FromFolder, Node, Notice, Page, Reply, Request, Sent, Waiting,
};
use bark_proto::{
    Draft, Frame, MachineKey, Message, MessageId, Refusal, SentFile, SigningKey, Text,
};
use bark_testkit::network::own_address;
use bark_testkit::wait::{DEADLINE, INTERVAL, LONG};
use tempfile::TempDir;
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use tokio::time::{sleep, timeout};

pub const MIB: usize = 1024 * 1024;
/// Nothing more happens after this long.
pub const QUIET: Duration = Duration::from_millis(500);
pub const MINUTE: Duration = Duration::from_secs(60);

pub const ONE_AT_A_TIME: Refusal = Refusal::OneAtATime;
pub const NO_ROOM: Refusal = Refusal::NoRoom;
pub const BAD_FILES: Refusal = Refusal::BadFiles;

/// The machine that takes the files.
pub struct Computer {
    pub root: TempDir,
    pub folders: Folders,
    pub at: SocketAddr,
    /// How long a message rests that there was no room for, and one that is damaged each time.
    pub rests: Option<(Duration, Duration)>,
    pub node: Option<(oneshot::Sender<()>, JoinHandle<()>)>,
}

pub async fn node(folders: &Folders, rests: Option<(Duration, Duration)>) -> Node {
    let node = Node::start(folders, None).await.unwrap();
    let node = node.settled_after(Duration::ZERO, Duration::ZERO);
    match rests {
        Some((short, long)) => node.rests_for(short, long),
        None => node,
    }
}

impl Computer {
    pub async fn new(config: &str) -> Self {
        let root = tempfile::tempdir().unwrap();
        let folders = Folders {
            config: root.path().join("config"),
            data: root.path().join("data"),
            runtime: root.path().join("run"),
        };
        folders.prepare().unwrap();
        let mut computer = Self {
            root,
            folders,
            at: own_address(),
            rests: None,
            node: None,
        };
        computer.configure(config);
        computer.start().await;
        computer
    }

    pub fn configure(&self, more: &str) {
        let free = match more.contains("files_leave_free") {
            true => "",
            false => "files_leave_free = 0\n",
        };
        let config = format!("listen = \"{}\"\n{free}{more}\n", self.at);
        fs::write(self.folders.config.join("config.toml"), config).unwrap();
    }

    pub async fn start(&mut self) {
        let node = node(&self.folders, self.rests).await;
        let (stop, stopped) = oneshot::channel();
        let runs = tokio::spawn(node.run(async { drop(stopped.await) }));
        self.node = Some((stop, runs));
    }

    pub async fn stop(&mut self) {
        let (stop, runs) = self.node.take().unwrap();
        drop(stop);
        timeout(DEADLINE, runs).await.unwrap().unwrap();
        until_free(self.at).await;
    }

    pub async fn client(&self) -> Client {
        Client::connect(&self.folders).await.unwrap()
    }

    pub async fn session(&self, name: &str) -> Client {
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

    pub fn arrived(&self, id: MessageId) -> PathBuf {
        self.folders.data.join("files").join(id.to_string())
    }

    pub fn half(&self, by: &MachineKey, id: MessageId) -> PathBuf {
        let half = self.folders.data.join("half").join(by.to_string());
        half.join(id.to_string())
    }

    pub async fn nothing_stays(&self) {
        let data = &self.folders.data;
        let none = || tree(&data.join("files")).is_empty() && tree(&data.join("half")).is_empty();
        soon("nothing stays", none).await;
    }
}

impl Computer {
    pub fn work(&self) -> PathBuf {
        self.root.path().join("work")
    }

    /// In the folder that its sessions work in.
    pub fn writes(&self, files: &[(&str, Vec<u8>)]) {
        for (name, bytes) in files {
            let path = self.work().join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, bytes).unwrap();
        }
    }

    /// All that is in that folder, to these.
    pub fn send(&self, to: &[(&str, MessageId)]) -> Request {
        self.send_these(to, &["."])
    }

    pub fn send_these(&self, to: &[(&str, MessageId)], paths: &[&str]) -> Request {
        let is = FolderId::of(&self.work()).unwrap();
        Request::SendFiles {
            to: to
                .iter()
                .map(|(to, id)| (to.parse().unwrap(), *id))
                .collect(),
            text: Text::from("look"),
            content_type: None,
            in_reply_to: None,
            no_hurry: false,
            quiet: Vec::new(),
            files: FromFolder {
                folder: self.work().into(),
                is: Some((is.disk, is.number)),
                paths: paths.iter().map(|path| (*path).to_owned()).collect(),
            },
        }
    }

    /// `self` calls the other one laptop, and is desk there.
    pub async fn pairs_with(&self, other: &Self) {
        let mut inviting = self.client().await;
        let invite = Request::Invite("laptop".parse().unwrap());
        let Reply::Invited(code) = ask(&mut inviting, invite).await else {
            panic!("no code");
        };
        let label = "desk".parse().unwrap();
        let joined = ask(&mut other.client().await, Request::Join { code, label }).await;
        assert!(matches!(joined, Reply::Paired { .. }), "{joined:?}");
        let invited = ask(&mut inviting, Request::Invited).await;
        assert!(matches!(invited, Reply::Paired { .. }), "{invited:?}");
    }
}

/// How each copy stands.
pub async fn sends(client: &mut Client, request: &Request) -> Vec<Sent> {
    match ask(client, request.clone()).await {
        Reply::Sent { outcomes, .. } => outcomes.iter().map(|it| it.state).collect(),
        other => panic!("{other:?}"),
    }
}

pub async fn until_there(client: &mut Client, id: MessageId) {
    let there = async {
        while !inbox(client).await.iter().any(|it| it.message.id == id) {
            sleep(INTERVAL).await;
        }
    };
    timeout(LONG, there).await.expect("it does not arrive");
}

pub async fn notices(client: &mut Client) -> Vec<Notice> {
    match ask(client, Request::Inbox { after: 0 }).await {
        Reply::Inbox { notices, .. } => notices.notices,
        other => panic!("{other:?}"),
    }
}

pub async fn until_noticed(client: &mut Client) -> Notice {
    let noticed = async {
        loop {
            if let Some(notice) = notices(client).await.pop() {
                return notice;
            }
            sleep(INTERVAL).await;
        }
    };
    timeout(LONG, noticed)
        .await
        .expect("nobody says how it ended")
}

pub async fn ask(client: &mut Client, request: Request) -> Reply {
    let answer = timeout(LONG, client.ask(&request)).await;
    answer.expect("no answer").unwrap()
}

/// A node that ran in this process gives its port back some seconds after its end.
pub async fn until_free(port: SocketAddr) {
    let waits = async {
        while UdpSocket::bind(port).is_err() {
            sleep(INTERVAL).await;
        }
    };
    timeout(LONG, waits).await.expect("it is not free");
}

pub async fn soon(what: &str, mut is_so: impl FnMut() -> bool) {
    let waits = async {
        while !is_so() {
            sleep(INTERVAL).await;
        }
    };
    timeout(DEADLINE, waits).await.expect(what);
}

/// What lies below a folder, and in which files.
pub fn tree(folder: &Path) -> BTreeMap<String, Vec<u8>> {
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

pub async fn inbox(client: &mut Client) -> Vec<Waiting> {
    match ask(client, Request::Inbox { after: 0 }).await {
        Reply::Inbox {
            page: Page { messages, .. },
            ..
        } => messages,
        other => panic!("{other:?}"),
    }
}

pub async fn ack(client: &mut Client, id: MessageId) {
    // Only what was listed can be acknowledged.
    inbox(client).await;
    let acked = ask(client, Request::Ack(vec![id])).await;
    assert_eq!(acked, Reply::Acked(vec![Acked::Now]));
}

/// The machine that has the files.
pub struct Giver {
    pub work: TempDir,
    pub secret: LinkSecret,
    pub at: SocketAddr,
    pub keeper: Option<Keeper>,
    pub connection: Option<Connection>,
    pub signs: SigningKey,
    /// The other one.
    pub node: MachineKey,
    pub link: (LinkKey, SocketAddr),
    /// How many pieces have left.
    pub given: usize,
}

/// What a giver sees next.
pub enum Seen {
    Said(Frame),
    Asked(Box<Giving>),
}

impl Giver {
    pub async fn of(computer: &Computer, label: &str) -> Self {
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

    pub async fn connect(&mut self) {
        let keeper = Keeper::open(&self.secret, self.at, [self.link]).await;
        self.keeper = Some(keeper.unwrap());
        self.until_connected().await;
    }

    /// The first connection may be replaced at once, if both have dialled. The one where the node answers stays.
    pub async fn until_connected(&mut self) {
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

    pub async fn leave(&mut self) {
        self.connection = None;
        self.keeper.take().unwrap().close().await;
        until_free(self.at).await;
    }

    pub fn key(&self) -> MachineKey {
        self.signs.machine_key()
    }

    pub async fn say(&mut self, frame: Frame) {
        let connection = self.connection.as_mut().unwrap();
        connection.send(&frame).await.unwrap();
    }

    /// What comes next, whatever it is.
    pub async fn sees(&mut self) -> Seen {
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

    pub async fn hears(&mut self) -> Frame {
        match self.sees().await {
            Seen::Said(frame) => frame,
            Seen::Asked(_) => panic!("it fetches"),
        }
    }

    pub async fn is_asked(&mut self) -> Giving {
        match self.sees().await {
            Seen::Asked(giving) => *giving,
            Seen::Said(frame) => panic!("{frame:?}"),
        }
    }

    pub async fn sees_nothing(&mut self) {
        self.sees_nothing_for(QUIET).await;
    }

    pub async fn sees_nothing_for(&mut self, time: Duration) {
        match timeout(time, self.sees()).await {
            Err(_) => {}
            Ok(Seen::Said(frame)) => panic!("{frame:?}"),
            Ok(Seen::Asked(_)) => panic!("it fetches"),
        }
    }

    /// Makes these files, and offers them as they are.
    pub fn makes(&self, files: &[(&str, Vec<u8>)]) -> (Folder, Vec<Found>) {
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

    pub fn message(&self, to: &str, id: MessageId, files: Vec<SentFile>) -> Message {
        let draft = Draft {
            id,
            from: "api".parse().unwrap(),
            from_id: None,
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

    pub async fn offers(&mut self, to: &str, id: MessageId, files: Vec<SentFile>) {
        self.offers_for(MINUTE, to, id, files).await;
    }

    pub async fn offers_for(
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
    pub async fn gives(&mut self, mut giving: Giving, given: &mut Given, most: usize) -> bool {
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

pub fn sent(found: &[Found]) -> Vec<SentFile> {
    let file = |file: &Found| SentFile {
        name: file.name.as_str().to_owned(),
        bytes: file.bytes,
        hash: file.hash.into(),
    };
    found.iter().map(file).collect()
}

/// No two pieces of it are the same.
pub fn bytes(length: usize) -> Vec<u8> {
    let words = (0..=length / 8).flat_map(|it| (it as u64).to_le_bytes());
    words.take(length).collect()
}

pub fn some() -> Vec<(&'static str, Vec<u8>)> {
    vec![
        ("a", b"one".to_vec()),
        ("docs/empty", Vec::new()),
        ("docs/large", bytes(5 * MIB + 7)),
    ]
}

pub fn as_made(files: &[(&str, Vec<u8>)]) -> BTreeMap<String, Vec<u8>> {
    let files = files.iter();
    files
        .map(|(name, bytes)| ((*name).to_owned(), bytes.clone()))
        .collect()
}

pub fn refused(id: MessageId, reason: Refusal) -> Frame {
    Frame::Refused { id, reason }
}
