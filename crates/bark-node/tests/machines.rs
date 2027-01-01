//! Two nodes that pair, inside the test's own process.

use std::cell::Cell;
use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::net::{SocketAddr, UdpSocket};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime};

use bark_link::{Code, Connection, Joined, Link, LinkSecret, PairingPort};
use bark_node::{
    Acked, BROADCAST_MAX, Change, Client, Elsewhere, Folders, LinkState, Machine, MessageId,
    Missed, Node, PairingCode, Reply, Request, Sent, Status, Text, Unread, log_to_file, store_key,
};
use bark_proto::{
    Broadcast, Draft, End, Frame, HOPS_MAX, MachineKey, MailboxId, Message, Presence, Refusal,
    Renamed, SESSIONS_MAX, SigningKey,
};
use bark_store::Store;
use bark_testkit::clock::movable;
use bark_testkit::network::own_address;
use bark_testkit::wait::{DEADLINE, LONG};
use tempfile::TempDir;
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use tokio::time::{sleep, timeout};

struct Computer {
    _root: TempDir,
    folders: Folders,
    at: SocketAddr,
    node: Option<(oneshot::Sender<()>, JoinHandle<()>)>,
}

impl Computer {
    async fn new() -> Self {
        let mut machine = Self::off();
        machine.listens_on(&machine.at.to_string());
        machine.start().await;
        machine
    }

    /// Its node does not run yet.
    fn off() -> Self {
        let root = tempfile::tempdir().unwrap();
        let folders = Folders {
            config: root.path().join("config"),
            data: root.path().join("data"),
            runtime: root.path().join("run"),
        };
        folders.prepare().unwrap();
        Self {
            _root: root,
            folders,
            at: own_address(),
            node: None,
        }
    }

    fn listens_on(&self, address: &str) {
        self.configure(address, "");
    }

    /// With more lines in its configuration.
    fn configure(&self, address: &str, more: &str) {
        let config = format!("listen = \"{address}\"\n{more}");
        fs::write(self.folders.config.join("config.toml"), config).unwrap();
    }

    async fn start(&mut self) {
        self.start_with(|node| node.settled_after(Duration::ZERO, Duration::ZERO))
            .await;
    }

    async fn start_with(&mut self, change: impl FnOnce(Node) -> Node) {
        let node = change(Node::start(&self.folders, None).await.unwrap());
        let (stop, stopped) = oneshot::channel();
        let runs = tokio::spawn(node.run(async { drop(stopped.await) }));
        self.node = Some((stop, runs));
    }

    async fn stop(&mut self) {
        let (stop, runs) = self.node.take().unwrap();
        drop(stop);
        timeout(DEADLINE, runs).await.unwrap().unwrap();
        // A real one ends its process, and that frees the port at once.
        until_free(self.at).await;
    }

    async fn client(&self) -> Client {
        Client::connect(&self.folders).await.unwrap()
    }

    async fn ask(&self, request: Request) -> Reply {
        ask(&mut self.client().await, request).await
    }

    async fn status(&self) -> Status {
        match self.ask(Request::Status).await {
            Reply::Status(status) => status,
            other => panic!("{other:?}"),
        }
    }

    async fn paired(&self) -> Vec<Machine> {
        self.status().await.machines
    }

    async fn until_connected(&self, is_connected: bool) {
        let so = async {
            while self.paired().await[0].is_connected != is_connected {
                sleep(Duration::from_millis(20)).await;
            }
        };
        timeout(DEADLINE, so).await.expect("it stayed as it was");
    }

    /// The code, and the connection that keeps the invite.
    async fn invite(&self, label: &str) -> (PairingCode, Client) {
        let mut client = self.client().await;
        match ask(&mut client, Request::Invite(label.parse().unwrap())).await {
            Reply::Invited(code) => (code, client),
            other => panic!("{other:?}"),
        }
    }

    async fn join(&self, code: &PairingCode, label: &str) -> Reply {
        let (code, label) = (code.clone(), label.parse().unwrap());
        self.ask(Request::Join { code, label }).await
    }
}

async fn ask(client: &mut Client, request: Request) -> Reply {
    // The node waits up to 10 seconds for another machine.
    timeout(LONG, client.ask(&request))
        .await
        .expect("no answer")
        .unwrap()
}

async fn until_free(port: SocketAddr) {
    let free = async {
        while UdpSocket::bind(port).is_err() {
            sleep(Duration::from_millis(20)).await;
        }
    };
    timeout(DEADLINE, free).await.expect("it is still open");
}

fn why(reply: Reply) -> String {
    match reply {
        Reply::Rejected(why) | Reply::NotYet(why) => why,
        other => panic!("{other:?}"),
    }
}

fn labels(machines: &[Machine]) -> Vec<&str> {
    machines.iter().map(|it| it.label.as_str()).collect()
}

async fn two() -> (Computer, Computer) {
    (Computer::new().await, Computer::new().await)
}

/// A machine that has the code but only does as it is told.
struct Raw(LinkSecret, SigningKey);

impl Raw {
    fn new() -> Self {
        Self(LinkSecret::generate(), SigningKey::generate())
    }

    /// The other one has stored the pairing, and waits to hear that this one has too.
    async fn join(&self, code: &PairingCode) -> Joined {
        let code = code.as_str().parse().unwrap();
        let joined = bark_link::join(&self.0, &self.1, own_address(), &code).await;
        joined.unwrap()
    }
}

async fn paired() -> (Computer, Computer) {
    let (one, other) = two().await;
    pair(&one, &other).await;
    (one, other)
}

/// `one` calls the other one laptop, and `other` calls this one desk.
async fn pair(one: &Computer, other: &Computer) {
    pair_as(one, other, ["laptop", "desk"]).await;
}

/// With what `one` calls the other one, and then what `other` calls this one.
async fn pair_as(one: &Computer, other: &Computer, [its, own]: [&str; 2]) {
    let (code, mut inviting) = one.invite(its).await;
    let joined = other.join(&code, own).await;
    assert!(matches!(joined, Reply::Paired { .. }), "{joined:?}");
    let invited = ask(&mut inviting, Request::Invited).await;
    assert!(matches!(invited, Reply::Paired { .. }), "{invited:?}");
}

#[tokio::test]
async fn two_machines_pair_and_connect() {
    let (one, other) = two().await;
    let keys = [one.status().await.machine, other.status().await.machine];
    let (code, mut inviting) = one.invite("laptop").await;
    let waits = tokio::spawn(async move { ask(&mut inviting, Request::Invited).await });
    let expected = |label: &str, key| Reply::Paired {
        label: label.parse().unwrap(),
        key,
        is_confirmed: true,
    };
    let joined = other.join(&code, "desk").await;
    assert_eq!(joined, expected("desk", keys[0]));
    assert_eq!(waits.await.unwrap(), expected("laptop", keys[1]));

    for (machine, label, key, at) in [
        (&one, "laptop", keys[1], other.at),
        (&other, "desk", keys[0], one.at),
    ] {
        machine.until_connected(true).await;
        let status = machine.status().await;
        assert_eq!(status.link, Some(LinkState::Open(machine.at)));
        let expected = Machine {
            label: label.parse().unwrap(),
            key,
            address: at,
            is_connected: true,
            since: status.machines[0].since,
            why: None,
        };
        assert_eq!(status.machines, [expected]);
        assert!(status.machines[0].since.is_some());
    }
}

#[tokio::test]
async fn a_pairing_outlives_both_nodes() {
    let (mut one, mut other) = paired().await;
    other.until_connected(true).await;
    one.stop().await;
    // It hears that at once, and not only when nothing comes any more.
    let soon = other.until_connected(false);
    timeout(Duration::from_secs(5), soon).await.unwrap();
    other.stop().await;
    one.start().await;
    other.start().await;
    one.until_connected(true).await;
    other.until_connected(true).await;
}

#[tokio::test]
async fn unpairing_ends_the_connection_at_once() {
    let (one, other) = paired().await;
    one.until_connected(true).await;
    other.until_connected(true).await;
    let unpair = || Request::Unpair("laptop".parse().unwrap());
    assert_eq!(one.ask(unpair()).await, Reply::Unpaired);
    assert_eq!(one.paired().await, []);
    let soon = other.until_connected(false);
    timeout(Duration::from_secs(5), soon).await.unwrap();
    let again = why(one.ask(unpair()).await);
    assert!(again.contains("laptop"), "{again}");
}

#[tokio::test]
async fn a_code_works_once_and_only_whole() {
    let (one, other) = two().await;
    let third = Computer::new().await;
    let (code, mut inviting) = one.invite("laptop").await;
    let wrong = PairingCode::new(code.as_str()[1..].into());
    let said = why(other.join(&wrong, "desk").await);
    assert!(said.contains("not a whole code"), "{said}");

    let real: Code = code.as_str().parse().unwrap();
    let guess = Code::new(real.address(), real.key()).to_string();
    let said = why(other.join(&PairingCode::new(guess), "desk").await);
    assert!(said.contains("wrong, too old, or was used"), "{said}");
    assert_eq!(one.paired().await, []);

    // Guessing has not ended the invite.
    let joined = other.join(&code, "desk").await;
    assert!(matches!(joined, Reply::Paired { .. }), "{joined:?}");
    let invited = ask(&mut inviting, Request::Invited).await;
    assert!(matches!(invited, Reply::Paired { .. }), "{invited:?}");
    // Its port is closed by now, so nobody answers.
    let (label, mut asking) = ("desk".parse().unwrap(), third.client().await);
    let join = Request::Join { code, label };
    let joined = asking.ask(&join);
    let said = why(timeout(LONG, joined).await.unwrap().unwrap());
    assert!(said.contains("used or too old"), "{said}");
    assert_eq!(labels(&one.paired().await), ["laptop"]);
    assert_eq!(third.paired().await, []);
}

/// The port is always the same one, so the first must be closed.
#[tokio::test]
async fn a_new_invite_takes_the_place_of_the_one_before() {
    let (one, other) = two().await;
    let (old, mut first) = one.invite("laptop").await;
    let waits = tokio::spawn(async move { ask(&mut first, Request::Invited).await });
    // Until it waits.
    sleep(Duration::from_millis(100)).await;
    let (new, _second) = one.invite("phone").await;
    let said = why(waits.await.unwrap());
    assert!(said.contains("newer invite"), "{said}");
    for code in [&old, &new] {
        let port = code.as_str().parse::<Code>().unwrap().address();
        assert_eq!(port, SocketAddr::new(one.at.ip(), one.at.port() + 1));
    }

    let said = why(other.join(&old, "desk").await);
    assert!(said.contains("wrong, too old, or was used"), "{said}");
    let joined = other.join(&new, "desk").await;
    assert!(matches!(joined, Reply::Paired { .. }), "{joined:?}");
    assert_eq!(labels(&one.paired().await), ["phone"]);
}

#[tokio::test]
async fn an_invite_ends_with_whoever_wanted_it() {
    let one = Computer::new().await;
    let (_code, inviting) = one.invite("laptop").await;
    let port = SocketAddr::new(one.at.ip(), one.at.port() + 1);
    assert!(UdpSocket::bind(port).is_err());
    drop(inviting);
    until_free(port).await;
}

#[tokio::test]
async fn a_code_that_nobody_uses_in_time_ends() {
    let one = Computer::new().await;
    let (_code, mut inviting) = one.invite("laptop").await;
    tokio::time::pause();
    tokio::time::advance(Duration::from_secs(10 * 60)).await;
    tokio::time::resume();
    let said = why(ask(&mut inviting, Request::Invited).await);
    assert!(said.contains("in time"), "{said}");
    until_free(SocketAddr::new(one.at.ip(), one.at.port() + 1)).await;
}

/// Otherwise anybody who talks to the node could hear whom somebody else has invited.
#[tokio::test]
async fn only_whoever_invited_hears_how_it_went() {
    let one = Computer::new().await;
    let (_code, _inviting) = one.invite("laptop").await;
    let said = why(one.ask(Request::Invited).await);
    assert!(said.contains("no invite"), "{said}");
}

#[tokio::test]
async fn a_session_cannot_pair() {
    let (one, other) = two().await;
    let (code, _inviting) = one.invite("laptop").await;
    let mut session = other.client().await;
    let enter = Request::Enter {
        folder: "/work/app".into(),
        before: None,
        conversation: None,
        window: None,
        agent: None,
        shares_parent: false,
        starters: None,
        is_certain: false,
    };
    ask(&mut session, enter).await;
    let label = || "desk".parse().unwrap();
    for request in [
        Request::Invite(label()),
        Request::Invited,
        Request::Join {
            code,
            label: label(),
        },
        Request::Unpair(label()),
    ] {
        let reply = ask(&mut session, request.clone()).await;
        assert!(matches!(reply, Reply::Failed(_)), "{request:?}: {reply:?}");
    }
    assert_eq!(other.paired().await, []);
}

/// It finds out before the other machine believes that it is paired.
#[tokio::test]
async fn a_name_that_another_machine_has_is_refused_first() {
    let (one, other) = paired().await;
    let third = Computer::new().await;
    let (code, _inviting) = third.invite("laptop").await;
    let said = why(other.join(&code, "desk").await);
    assert!(said.contains("another machine is paired as desk"), "{said}");
    assert_eq!(third.paired().await, []);

    let (code, _inviting) = one.invite("laptop").await;
    let said = why(other.join(&code, "bench").await);
    assert!(said.contains("already, as desk"), "{said}");
    // The same name again repairs a pairing that only one side has.
    let joined = other.join(&code, "desk").await;
    assert!(matches!(joined, Reply::Paired { .. }), "{joined:?}");
    assert_eq!(labels(&other.paired().await), ["desk"]);
}

/// Whoever invited can repair it while the invite goes on.
#[tokio::test]
async fn whoever_invited_hears_why_a_machine_was_turned_away() {
    let (one, _other) = paired().await;
    let third = Computer::new().await;
    let (code, mut inviting) = one.invite("laptop").await;
    let said = why(third.join(&code, "desk").await);
    assert!(said.contains("wrong, too old, or was used"), "{said}");
    let said = why(ask(&mut inviting, Request::Invited).await);
    assert!(said.contains("bark unpair laptop"), "{said}");
    one.ask(Request::Unpair("laptop".parse().unwrap())).await;
    let joined = third.join(&code, "desk").await;
    assert!(matches!(joined, Reply::Paired { .. }), "{joined:?}");
}

#[tokio::test]
async fn a_machine_does_not_pair_with_itself() {
    let one = Computer::new().await;
    let (code, _inviting) = one.invite("laptop").await;
    let said = why(one.join(&code, "desk").await);
    assert!(said.contains("itself"), "{said}");
}

#[tokio::test]
async fn without_an_address_it_says_where_to_name_one() {
    let mut one = Computer::off();
    one.start().await;
    assert_eq!(one.status().await.link, Some(LinkState::Off));
    assert!(!one.folders.config.join("link.key").exists());
    let said = why(one.ask(Request::Invite("laptop".parse().unwrap())).await);
    assert!(
        said.contains("listen") && said.contains("config.toml"),
        "{said}"
    );
}

/// A laptop that is elsewhere now. Its sessions still talk to each other.
#[tokio::test]
async fn an_address_that_it_does_not_have_stops_nothing() {
    let mut one = Computer::off();
    // Nobody has an address of this network, which is for examples.
    one.listens_on("192.0.2.1");
    one.start().await;
    let status = one.status().await;
    let Some(LinkState::Closed(why_not)) = status.link else {
        panic!("{status:?}");
    };
    assert!(why_not.contains("192.0.2.1:7710"), "{why_not}");
    let said = why(one.ask(Request::Invite("laptop".parse().unwrap())).await);
    assert!(said.contains(&why_not), "{said}");
}

/// The link listens on one address, and its socket is never bound again. So when this machine loses
/// that address, status says so. Once it is back, the link works again.
#[tokio::test]
async fn status_says_when_this_machine_lost_the_address_that_it_listens_on() {
    let holds = Arc::new(AtomicBool::new(true));
    let mut one = Computer::off();
    one.listens_on(&one.at.to_string());
    let its = holds.clone();
    let has = move |_| its.load(Ordering::Relaxed);
    one.start_with(|node| node.addresses(has)).await;
    assert_eq!(one.status().await.link, Some(LinkState::Open(one.at)));

    holds.store(false, Ordering::Relaxed);
    let status = one.status().await;
    let Some(LinkState::Closed(why_not)) = status.link else {
        panic!("{status:?}");
    };
    let ip = one.at.ip().to_string();
    assert!(
        why_not.contains(&format!("does not have {ip}")),
        "{why_not}"
    );
    assert!(why_not.contains("`listen`"), "{why_not}");
    // No machine could reach the address that an invite names.
    let said = why(one.ask(Request::Invite("laptop".parse().unwrap())).await);
    assert!(said.contains(&why_not), "{said}");

    holds.store(true, Ordering::Relaxed);
    assert_eq!(one.status().await.link, Some(LinkState::Open(one.at)));
}

#[test]
fn this_machine_has_its_own_addresses_only() {
    assert!(bark_node::has_address(own_address().ip()));
    // Nobody has an address of this network, which is for examples.
    assert!(!bark_node::has_address("192.0.2.1".parse().unwrap()));
}

/// The database is from before there was a link, and the port is taken by somebody else.
#[tokio::test]
async fn an_older_database_gets_a_key_and_a_taken_port_is_said() {
    let mut one = Computer::off();
    let key = store_key(&one.folders, None).unwrap();
    bark_node::signing_key(&one.folders, None).unwrap();
    drop(Store::open(&one.folders.database(), &key).await.unwrap());
    one.listens_on(&one.at.to_string());
    one.start().await;
    assert_eq!(one.status().await.link, Some(LinkState::Open(one.at)));

    let pairing = SocketAddr::new(one.at.ip(), one.at.port() + 1);
    let other = PairingPort::open(&LinkSecret::generate(), pairing)
        .await
        .unwrap();
    let invite = || Request::Invite("laptop".parse().unwrap());
    let said = why(one.ask(invite()).await);
    assert!(said.contains(&pairing.to_string()), "{said}");
    other.close().await;
    let invited = one.ask(invite()).await;
    assert!(matches!(invited, Reply::Invited(_)), "{invited:?}");
}

#[test]
fn a_code_is_never_shown_by_accident() {
    let code = PairingCode::new("bark-secret".into());
    let label = "desk".parse().unwrap();
    let reply = Reply::Invited(code.clone());
    let request = Request::Join { code, label };
    let shown = format!("{request:?} {reply:?}");
    assert!(!shown.contains("secret"), "{shown}");
}

/// As when a node takes the place of another that is still closing.
#[tokio::test]
async fn a_port_that_gets_free_is_soon_used() {
    let mut one = Computer::off();
    one.listens_on(&one.at.to_string());
    let other = UdpSocket::bind(one.at).unwrap();
    one.start().await;
    let status = one.status().await;
    assert!(
        matches!(status.link, Some(LinkState::Closed(_))),
        "{status:?}"
    );
    drop(other);
    let open = async {
        while one.status().await.link != Some(LinkState::Open(one.at)) {
            sleep(Duration::from_millis(20)).await;
        }
    };
    timeout(DEADLINE, open).await.expect("it did not try again");
}

/// Whoever unpairs a machine that did not confirm wants to begin again.
#[tokio::test]
async fn unpairing_a_machine_that_used_the_code_ends_the_invite() {
    let one = Computer::new().await;
    let (code, mut inviting) = one.invite("laptop").await;
    drop(Raw::new().join(&code).await);
    let said = why(ask(&mut inviting, Request::Invited).await);
    assert!(said.contains("bark unpair laptop"), "{said}");
    let waits = tokio::spawn(async move { ask(&mut inviting, Request::Invited).await });
    let unpair = Request::Unpair("laptop".parse().unwrap());
    assert_eq!(one.ask(unpair).await, Reply::Unpaired);
    let said = why(waits.await.unwrap());
    assert!(said.contains("ended"), "{said}");
    until_free(SocketAddr::new(one.at.ip(), one.at.port() + 1)).await;
}

/// A machine that lost the answer asks again, and the first answer is given up only later.
#[tokio::test]
async fn a_late_answer_does_not_hide_that_they_are_paired() {
    let one = Computer::new().await;
    let (code, mut inviting) = one.invite("laptop").await;
    let raw = Raw::new();
    let _lost = raw.join(&code).await;
    raw.join(&code).await.confirm().await;
    until_free(SocketAddr::new(one.at.ip(), one.at.port() + 1)).await;
    sleep(Duration::from_millis(300)).await;
    let invited = ask(&mut inviting, Request::Invited).await;
    assert!(
        matches!(invited, Reply::Paired { is_confirmed, .. } if is_confirmed),
        "{invited:?}"
    );
}

/// Both names were free when they asked.
#[tokio::test]
async fn whoever_joins_two_at_once_hears_that_one_believes_it() {
    let (one, other) = two().await;
    let third = Computer::new().await;
    let (first, _first) = one.invite("laptop").await;
    let (second, _second) = other.invite("laptop").await;
    let (first, second) = tokio::join!(third.join(&first, "desk"), third.join(&second, "desk"));
    let (joined, refused) = match first {
        Reply::Paired { .. } => (first, second),
        _ => (second, first),
    };
    assert!(matches!(joined, Reply::Paired { .. }), "{joined:?}");
    let said = why(refused);
    assert!(said.contains("believes that it is paired"), "{said}");
}

#[tokio::test]
async fn whoever_lost_the_key_of_the_link_can_still_unpair() {
    let (mut one, _other) = paired().await;
    one.stop().await;
    fs::remove_file(one.folders.config.join("link.key")).unwrap();
    let error = Node::start(&one.folders, None).await.err().unwrap();
    let said = error.to_string();
    assert!(
        said.contains("`listen`") && said.contains("unpair"),
        "{said}"
    );
    fs::write(one.folders.config.join("config.toml"), "").unwrap();
    one.start().await;
    let unpair = Request::Unpair("laptop".parse().unwrap());
    assert_eq!(one.ask(unpair).await, Reply::Unpaired);
    one.stop().await;
    one.listens_on(&one.at.to_string());
    one.start().await;
    assert_eq!(one.status().await.link, Some(LinkState::Open(one.at)));
}

/// The list of paired machines is read again when the link opens.
#[tokio::test]
async fn a_machine_unpaired_while_the_link_was_closed_stays_out() {
    let (mut one, other) = paired().await;
    one.stop().await;
    let taken = UdpSocket::bind(one.at).unwrap();
    one.start().await;
    let status = one.status().await;
    assert!(
        matches!(status.link, Some(LinkState::Closed(_))),
        "{status:?}"
    );
    let unpair = Request::Unpair("laptop".parse().unwrap());
    assert_eq!(one.ask(unpair).await, Reply::Unpaired);
    drop(taken);
    let open = async {
        while one.status().await.link != Some(LinkState::Open(one.at)) {
            sleep(Duration::from_millis(20)).await;
        }
    };
    timeout(DEADLINE, open).await.expect("it did not try again");
    // Long enough for the other one to dial again.
    sleep(Duration::from_secs(5)).await;
    assert!(!other.paired().await[0].is_connected);
}

/// Whoever paired, maybe an agent through its shell: every session hears it.
#[tokio::test]
async fn every_session_hears_of_a_new_pairing_once() {
    let (one, other) = two().await;
    let mut session = one.client().await;
    let enter = Request::Enter {
        folder: "/work/app".into(),
        before: None,
        conversation: None,
        window: None,
        agent: None,
        shares_parent: false,
        starters: None,
        is_certain: false,
    };
    ask(&mut session, enter).await;
    let before = std::time::SystemTime::now();
    let (code, mut inviting) = one.invite("laptop").await;
    other.join(&code, "desk").await;
    ask(&mut inviting, Request::Invited).await;
    let key = other.status().await.machine;
    let Reply::Inbox { pairings, .. } = ask(&mut session, Request::Inbox { after: 0 }).await else {
        panic!("not an inbox");
    };
    assert_eq!(pairings.len(), 1, "{pairings:?}");
    let news = &pairings[0];
    assert_eq!(
        (news.change, news.label.as_str(), news.machine),
        (Change::Paired, "laptop", key)
    );
    let at = std::time::UNIX_EPOCH + Duration::from_millis(news.at.try_into().unwrap());
    assert!(at >= before - Duration::from_secs(1), "{news:?}");
    let Reply::Inbox { pairings, .. } = ask(&mut session, Request::Inbox { after: 0 }).await else {
        panic!("not an inbox");
    };
    assert_eq!(pairings, []);
    let since = one.paired().await[0].since.unwrap();
    assert_eq!(since, news.at, "the same moment");
}

impl Computer {
    async fn session(&self, folder: &str) -> Client {
        self.session_in(folder, None).await
    }

    async fn session_in(&self, folder: &str, conversation: Option<&str>) -> Client {
        let mut client = self.client().await;
        let request = Request::Enter {
            folder: folder.into(),
            before: None,
            conversation: conversation.map(Into::into),
            window: None,
            agent: None,
            shares_parent: false,
            starters: None,
            is_certain: false,
        };
        match ask(&mut client, request).await {
            Reply::Entered(_) => client,
            other => panic!("{other:?}"),
        }
    }
}

/// The same request again only says how it stands.
fn send_to(to: &str, id: MessageId, text: &str) -> Request {
    Request::Send {
        to: vec![(to.parse().unwrap(), id)],
        text: Text::from(text),
        content_type: None,
        in_reply_to: None,
        forward: None,
        no_hurry: false,
        quiet: Vec::new(),
    }
}

fn answer_to(to: &str, question: MessageId, text: &str) -> Request {
    Request::Send {
        to: vec![(to.parse().unwrap(), MessageId::random())],
        text: Text::from(text),
        content_type: None,
        in_reply_to: Some(question),
        forward: None,
        no_hurry: false,
        quiet: Vec::new(),
    }
}

async fn state(client: &mut Client, request: &Request) -> Sent {
    match ask(client, request.clone()).await {
        Reply::Sent { outcomes, .. } => outcomes[0].state,
        other => panic!("{other:?}"),
    }
}

async fn until_sent(client: &mut Client, request: &Request, expected: Sent) {
    let so = async {
        while state(client, request).await != expected {
            sleep(Duration::from_millis(20)).await;
        }
    };
    timeout(DEADLINE, so).await.expect("it did not get there");
}

/// What waits there, once something does.
async fn arrived(client: &mut Client) -> Vec<Message> {
    let so = async {
        loop {
            if let Reply::Inbox { page, .. } = ask(client, Request::Inbox { after: 0 }).await
                && !page.messages.is_empty()
            {
                return page.messages.into_iter().map(|it| it.message).collect();
            }
            sleep(Duration::from_millis(20)).await;
        }
    };
    timeout(DEADLINE, so).await.expect("nothing arrived")
}

/// What is there now, maybe nothing.
async fn arrived_now(client: &mut Client) -> Vec<Message> {
    match ask(client, Request::Inbox { after: 0 }).await {
        Reply::Inbox { page, .. } => page.messages.into_iter().map(|it| it.message).collect(),
        other => panic!("{other:?}"),
    }
}

async fn notices(client: &mut Client) -> Vec<bark_store::Notice> {
    match ask(client, Request::Inbox { after: 0 }).await {
        Reply::Inbox { notices, .. } => notices.notices,
        other => panic!("{other:?}"),
    }
}

/// After this machine slept, its connections may be dead without anybody knowing. It does not wait
/// until they time out, but connects again at once.
#[tokio::test]
async fn after_this_machine_slept_it_connects_again_at_once() {
    // How far the clock that goes on in sleep is ahead of the one that stops, in ms.
    let ahead = Arc::new(AtomicU64::new(0));
    let mut one = Computer::off();
    one.listens_on(&one.at.to_string());
    let clocks = ahead.clone();
    let read = move || Some(Duration::from_millis(clocks.load(Ordering::Relaxed)));
    one.start_with(|node| node.clocks(read)).await;
    let mut web = one.session("/src/web").await;
    let mut peer = Peer::of(&one).await;

    ahead.store(60_000, Ordering::Relaxed);
    // Its next dial would come only after a back-off, or never while it trusts the old connection.
    let new = timeout(Duration::from_secs(3), peer.link.accept()).await;
    let new = new.expect("it did not dial again").unwrap();
    assert_eq!(new.peer(), peer.node_link);
    let old = timeout(DEADLINE, peer.connection.receive()).await;
    assert!(matches!(old, Ok(Err(_))), "{old:?}");
    peer.connection = new;

    let id = MessageId::random();
    assert_eq!(
        state(&mut web, &send_to("api@raw", id, "awake")).await,
        Sent::Queued
    );
    let heard = peer.hear().await;
    assert_eq!(id_of(&heard), id);
}

/// A message whose time ran out while it waited for its machine never gets there. Its sender hears
/// so once.
#[tokio::test]
async fn a_message_that_expired_while_it_waited_never_arrives_and_its_sender_hears_once() {
    let (mut one, mut other) = paired().await;
    other.stop().await;
    one.stop().await;
    one.configure(&one.at.to_string(), "message_ttl = \"1h\"");
    one.start().await;
    let mut api = one.session("/src/api").await;
    let id = MessageId::random();
    let request = send_to("web@laptop", id, "too late");
    assert_eq!(state(&mut api, &request).await, Sent::Queued);
    drop(api);
    one.stop().await;
    let later = Duration::from_secs(2 * 60 * 60);
    one.start_with(|node| node.clock(move || SystemTime::now() + later))
        .await;
    other.start().await;
    let mut web = other.session("/src/web").await;
    let mut api = one.session("/src/api").await;
    until_sent(&mut api, &request, Sent::Expired).await;
    let so = async {
        while !one.paired().await[0].is_connected {
            sleep(Duration::from_millis(20)).await;
        }
    };
    timeout(LONG, so).await.expect("they never connected");
    sleep(Duration::from_millis(500)).await;
    assert_eq!(arrived_now(&mut web).await.len(), 0);
    for _ in 0..2 {
        let notices = notices(&mut api).await;
        assert_eq!(notices.len(), 1, "{notices:?}");
        assert_eq!((notices[0].id, notices[0].end), (id, End::Expired));
    }
}

/// Expiry travels as time left, never as a date, so each machine keeps it by its own clock.
#[tokio::test]
async fn clocks_an_hour_apart_change_nothing_about_when_a_message_expires() {
    const HOUR: Duration = Duration::from_secs(60 * 60);
    for (ahead_there, ahead_here) in [(HOUR, Duration::ZERO), (Duration::ZERO, HOUR)] {
        let mut one = Computer::off();
        one.configure(&one.at.to_string(), "message_ttl = \"2h\"");
        one.start_with(|node| node.clock(move || SystemTime::now() + ahead_there))
            .await;
        let mut other = Computer::off();
        other.listens_on(&other.at.to_string());
        other
            .start_with(|node| node.clock(move || SystemTime::now() + ahead_here))
            .await;
        pair(&one, &other).await;
        let (mut api, web) = (
            one.session("/src/api").await,
            other.session("/src/web").await,
        );
        let request = send_to("web@laptop", MessageId::random(), "for two hours");
        state(&mut api, &request).await;
        // Not listed, so that it counts as unread.
        until_sent(&mut api, &request, Sent::Delivered).await;
        drop(web);
        other.stop().await;

        let key = store_key(&other.folders, None).unwrap();
        let web = "web".parse().unwrap();
        for (after, left) in [(HOUR + HOUR / 2, 1), (2 * HOUR + HOUR / 2, 0)] {
            let store = Store::open(&other.folders.database(), &key).await.unwrap();
            let store = store.with_clock(move || SystemTime::now() + ahead_here + after);
            let unread = store.unread(&web).await.unwrap();
            assert_eq!(
                unread.from.len(),
                left,
                "{ahead_there:?} {ahead_here:?} {after:?}"
            );
        }
    }
}

const HOUR: u64 = 60 * 60;

/// A message that nobody read in time ends when its mailbox is looked at. Its sender hears so then,
/// not at the next sweep.
#[tokio::test]
async fn a_message_that_expired_unread_on_the_other_machine_ends_at_its_sender_at_once() {
    let mut one = Computer::off();
    one.configure(&one.at.to_string(), "message_ttl = \"2h\"");
    one.start().await;
    let (ahead, clock) = movable();
    let mut other = Computer::off();
    other.listens_on(&other.at.to_string());
    other.start_with(|node| node.clock(clock)).await;
    pair(&one, &other).await;
    let (mut api, mut web) = (
        one.session("/src/api").await,
        other.session("/src/web").await,
    );
    let id = MessageId::random();
    let request = send_to("web@laptop", id, "nobody read me");
    state(&mut api, &request).await;
    until_sent(&mut api, &request, Sent::Delivered).await;

    ahead.store(3 * HOUR, Ordering::Relaxed);
    assert_eq!(arrived_now(&mut web).await.len(), 0);
    until_sent(&mut api, &request, Sent::Expired).await;
    let notices = notices(&mut api).await;
    assert_eq!(notices.len(), 1, "{notices:?}");
    assert_eq!((notices[0].id, notices[0].end), (id, End::Expired));
}

/// D13: what travels is the time that is left, so the wait at the sender counts too.
#[tokio::test]
async fn a_message_that_waited_at_its_sender_lives_only_what_is_left() {
    let (ahead, clock) = movable();
    let mut one = Computer::off();
    one.configure(&one.at.to_string(), "message_ttl = \"2h\"");
    one.start_with(|node| node.clock(clock)).await;
    let mut other = Computer::new().await;
    pair(&one, &other).await;
    // The message may come as soon as the other computer is there again, and before any session. Its mailbox has to be there.
    drop(other.session("/src/web").await);
    other.stop().await;
    let mut api = one.session("/src/api").await;
    let request = send_to("web@laptop", MessageId::random(), "an hour late");
    assert_eq!(state(&mut api, &request).await, Sent::Queued);
    ahead.store(HOUR, Ordering::Relaxed);
    other.start().await;
    until_sent(&mut api, &request, Sent::Delivered).await;
    other.stop().await;

    let key = store_key(&other.folders, None).unwrap();
    let web = "web".parse().unwrap();
    for (after, left) in [(HOUR / 2, 1), (HOUR + HOUR / 2, 0)] {
        let store = Store::open(&other.folders.database(), &key).await.unwrap();
        let store = store.with_clock(move || SystemTime::now() + Duration::from_secs(after));
        let unread = store.unread(&web).await.unwrap();
        assert_eq!(unread.from.len(), left, "after {after} s");
    }
}

#[tokio::test]
async fn a_message_reaches_a_session_on_the_other_machine_and_its_end_comes_back() {
    let (one, other) = paired().await;
    let (mut api, mut web) = (
        one.session("/src/api").await,
        other.session("/src/web").await,
    );
    let id = MessageId::random();
    let request = send_to("web@laptop", id, "hello");
    assert_eq!(state(&mut api, &request).await, Sent::Queued);

    let messages = arrived(&mut web).await;
    assert_eq!(messages.len(), 1);
    let message = &messages[0];
    assert_eq!((message.id, message.text.as_str()), (id, "hello"));
    assert_eq!(message.from_machine, one.status().await.machine);
    until_sent(&mut api, &request, Sent::Delivered).await;

    let acked = ask(&mut web, Request::Ack(vec![id])).await;
    assert_eq!(acked, Reply::Acked(vec![Acked::Now]));
    until_sent(&mut api, &request, Sent::Acked).await;
}

/// The hook hears only of the second one. `unread` is what the next prompt there mentions.
#[tokio::test]
async fn a_message_in_no_hurry_waits_on_the_other_machine_for_something_that_wakes() {
    let (one, other) = paired().await;
    let (mut api, mut web) = (
        one.session("/src/api").await,
        other.session("/src/web").await,
    );
    let session = std::os::unix::process::parent_id().cast_signed();
    let wait = Request::Wait {
        session,
        conversation: None,
        says_heard: false,
    };
    let mut hook = other.client().await;
    let wakes = tokio::spawn(async move { ask(&mut hook, wait).await });
    let mut calm = send_to("web@laptop", MessageId::random(), "thank you");
    let Request::Send { no_hurry, .. } = &mut calm else {
        unreachable!()
    };
    *no_hurry = true;
    state(&mut api, &calm).await;
    until_sent(&mut api, &calm, Sent::Delivered).await;
    let id = MessageId::random();
    let mut copy = send_to("web@laptop", id, "merged");
    let Request::Send { quiet, .. } = &mut copy else {
        unreachable!()
    };
    *quiet = vec![id];
    state(&mut api, &copy).await;
    until_sent(&mut api, &copy, Sent::Delivered).await;
    assert_eq!(unread(&other).await.len(), 1);
    assert!(!wakes.is_finished());

    let question = send_to("web@laptop", MessageId::random(), "are you there?");
    state(&mut api, &question).await;
    let Reply::Unread(heard) = wakes.await.unwrap() else {
        panic!("no news")
    };
    assert_eq!(heard.from.len(), 1);
    assert_eq!(heard.from[0].1, 3, "all, once it is awake");
    let messages = arrived(&mut web).await;
    let kinds: Vec<_> = messages.iter().map(|it| it.no_hurry).collect();
    assert_eq!(kinds, [true, true, false]);
}

#[tokio::test]
async fn a_message_for_a_machine_that_is_off_waits_and_arrives_when_it_is_back() {
    let (one, mut other) = paired().await;
    // Its mailbox has to exist before the node stops.
    drop(other.session("/src/web").await);
    other.stop().await;
    let mut api = one.session("/src/api").await;
    let request = send_to("web@laptop", MessageId::random(), "hello");
    let asked = timeout(Duration::from_secs(1), state(&mut api, &request));
    assert_eq!(asked.await.expect("it waited"), Sent::Queued);

    other.start().await;
    let mut web = other.session("/src/web").await;
    assert_eq!(arrived(&mut web).await[0].text.as_str(), "hello");
}

#[tokio::test]
async fn an_answer_goes_back_and_ends_what_it_answers() {
    let (one, other) = paired().await;
    let (mut api, mut web) = (
        one.session("/src/api").await,
        other.session("/src/web").await,
    );
    let question = MessageId::random();
    let asked = send_to("web@laptop", question, "which form?");
    state(&mut api, &asked).await;
    arrived(&mut web).await;

    let reply = answer_to("api@desk", question, "the long one");
    // Asked again, it says what the first time did.
    for expected in [Acked::Now, Acked::Before] {
        match ask(&mut web, reply.clone()).await {
            Reply::Sent { answered, .. } => assert_eq!(answered, Some(expected)),
            other => panic!("{other:?}"),
        }
    }
    let answer = &arrived(&mut api).await[0];
    assert_eq!(answer.in_reply_to, Some(question));
    assert_eq!(answer.depth, 1);
    until_sent(&mut api, &asked, Sent::Acked).await;
}

/// The word that the question was dealt with comes before the answer to it, and its name is another's by
/// then.
#[tokio::test]
async fn an_answer_goes_to_who_asked_and_not_to_who_has_the_name_now() {
    let (ahead, clock) = movable();
    let mut one = Computer::off();
    one.listens_on(&one.at.to_string());
    one.start_with(|node| {
        node.settled_after(Duration::ZERO, Duration::ZERO)
            .clock(clock)
    })
    .await;
    let other = Computer::new().await;
    pair(&one, &other).await;
    let (mut api, mut web) = (
        one.session("/src/api").await,
        other.session("/src/web").await,
    );
    let question = MessageId::random();
    let asked = send_to("web@laptop", question, "which form?");
    state(&mut api, &asked).await;
    arrived(&mut web).await;
    let renamed = ask(&mut api, Request::Rename("back".parse().unwrap())).await;
    assert_eq!(renamed, Reply::Renamed(Renamed::Done));
    ask(&mut web, Request::Ack(vec![question])).await;
    until_sent(&mut api, &asked, Sent::Acked).await;
    ahead.store(8 * 24 * HOUR, Ordering::Relaxed);
    let mut new = one.session("/other/api").await;

    let answer = answer_to("api@desk", question, "the long one");
    let plain = send_to("api@desk", MessageId::random(), "are you new?");
    for request in [&answer, &plain] {
        state(&mut web, request).await;
        until_sent(&mut web, request, Sent::Delivered).await;
    }
    for (session, expected) in [(&mut api, "the long one"), (&mut new, "are you new?")] {
        let messages = arrived(session).await;
        let texts: Vec<_> = messages.iter().map(|it| it.text.as_str()).collect();
        assert_eq!(texts, [expected]);
    }
}

#[tokio::test]
async fn an_unknown_name_there_ends_the_message_and_an_unknown_machine_is_refused_at_once() {
    let (one, _other) = paired().await;
    let mut api = one.session("/src/api").await;
    let id = MessageId::random();
    let request = send_to("nobody@laptop", id, "hello");
    state(&mut api, &request).await;
    until_sent(&mut api, &request, Sent::Refused).await;
    let notices = notices(&mut api).await;
    assert_eq!(notices.len(), 1, "{notices:?}");
    assert_eq!((notices[0].id, notices[0].end), (id, End::Refused));

    let request = send_to("web@nowhere", MessageId::random(), "hello");
    let why = why(ask(&mut api, request).await);
    assert!(why.contains("nowhere"), "{why}");
}

#[tokio::test]
async fn many_messages_arrive_in_order() {
    let (one, other) = paired().await;
    let (mut api, mut web) = (
        one.session("/src/api").await,
        other.session("/src/web").await,
    );
    let texts: Vec<_> = (0..40).map(|number| number.to_string()).collect();
    for text in &texts {
        state(&mut api, &send_to("web@laptop", MessageId::random(), text)).await;
    }
    // A page lists at most 20.
    let so = async {
        let (mut all, mut after) = (Vec::new(), 0);
        while all.len() < texts.len() {
            match ask(&mut web, Request::Inbox { after }).await {
                Reply::Inbox { page, .. } if !page.messages.is_empty() => {
                    after = page.messages.last().unwrap().position;
                    all.extend(page.messages.into_iter().map(|it| it.message.text));
                }
                _ => sleep(Duration::from_millis(20)).await,
            }
        }
        all
    };
    let arrived = timeout(DEADLINE, so).await.expect("not all arrived");
    let arrived: Vec<_> = arrived.iter().map(Text::as_str).collect();
    assert_eq!(arrived, texts);
}

/// A machine paired with a node, that sends and reads frames as the test says.
struct Peer {
    link: Link,
    connection: Connection,
    /// The node's link.
    node_link: bark_link::LinkKey,
    signs: SigningKey,
    /// The node's machine.
    node: MachineKey,
}

impl Peer {
    /// The node calls it `raw`.
    async fn of(computer: &Computer) -> Self {
        Self::named(computer, "raw").await
    }

    async fn named(computer: &Computer, label: &str) -> Self {
        let (secret, signs, at) = (
            LinkSecret::generate(),
            SigningKey::generate(),
            own_address(),
        );
        let (code, mut inviting) = computer.invite(label).await;
        let code = code.as_str().parse().unwrap();
        let joined = bark_link::join(&secret, &signs, at, &code).await.unwrap();
        let partner = joined.partner();
        joined.confirm().await;
        let invited = ask(&mut inviting, Request::Invited).await;
        assert!(matches!(invited, Reply::Paired { .. }), "{invited:?}");
        until_free(at).await;
        let mut link = Link::open(&secret, at, [(partner.link, partner.address)])
            .await
            .unwrap();
        // The node dials it.
        let connection = timeout(LONG, link.accept()).await.unwrap().unwrap();
        let mut peer = Self {
            link,
            connection,
            node_link: partner.link,
            signs,
            node: partner.machine,
        };
        // The node learns of it a moment later, and until then it asks this machine nothing. It answers once it
        // knows.
        peer.say(Frame::Who {}).await;
        assert!(matches!(peer.hear().await, Frame::Sessions { .. }));
        peer
    }

    async fn hear(&mut self) -> Frame {
        timeout(DEADLINE, self.connection.receive())
            .await
            .expect("it said nothing")
            .unwrap()
    }

    /// Nothing more comes within a while.
    async fn hears_nothing(&mut self) {
        let heard = timeout(Duration::from_millis(500), self.connection.receive()).await;
        assert!(heard.is_err(), "{heard:?}");
    }

    async fn say(&mut self, frame: Frame) {
        self.connection.send(&frame).await.unwrap();
    }

    /// For session `web` on the node, signed by `signs`.
    fn message(&self, signs: &SigningKey, text: &str) -> Frame {
        self.message_to("web", signs, text)
    }

    fn message_to(&self, to: &str, signs: &SigningKey, text: &str) -> Frame {
        self.message_as(MessageId::random(), to, signs, text)
    }

    fn message_as(&self, id: MessageId, to: &str, signs: &SigningKey, text: &str) -> Frame {
        let signed = signs.sign(Draft {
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
            text: Text::from(text),
        });
        Frame::Message {
            expires_in: Duration::from_secs(60),
            signed: Box::new(signed.into_message()),
        }
    }
}

fn id_of(frame: &Frame) -> MessageId {
    match frame {
        Frame::Message { signed, .. } => signed.id,
        Frame::Accepted { id }
        | Frame::Refused { id, .. }
        | Frame::Receipt { id, .. }
        | Frame::Confirmed { id } => *id,
        Frame::Who {} | Frame::Sessions { .. } => panic!("{frame:?}"),
    }
}

#[tokio::test]
async fn at_most_16_messages_are_on_their_way_to_a_machine() {
    let one = Computer::new().await;
    let mut peer = Peer::of(&one).await;
    let mut api = one.session("/src/api").await;
    for number in 0..20 {
        let to = format!("s{number}@raw");
        state(&mut api, &send_to(&to, MessageId::random(), "hello")).await;
    }
    let mut heard = Vec::new();
    for _ in 0..16 {
        heard.push(peer.hear().await);
    }
    peer.hears_nothing().await;

    peer.say(Frame::Accepted {
        id: id_of(&heard[0]),
    })
    .await;
    assert!(matches!(peer.hear().await, Frame::Message { .. }));
    peer.hears_nothing().await;
}

#[tokio::test]
async fn answers_that_come_twice_late_or_for_nothing_change_nothing() {
    let one = Computer::new().await;
    let mut peer = Peer::of(&one).await;
    let mut api = one.session("/src/api").await;
    let request = send_to("web@raw", MessageId::random(), "hello");
    state(&mut api, &request).await;
    let id = id_of(&peer.hear().await);

    let other = MessageId::random();
    for frame in [
        Frame::Accepted { id },
        Frame::Accepted { id },
        Frame::Accepted { id: other },
        Frame::Refused {
            id,
            reason: Refusal::UnknownRecipient,
        },
        Frame::Confirmed { id: other },
    ] {
        peer.say(frame).await;
    }
    until_sent(&mut api, &request, Sent::Delivered).await;
    for _ in 0..2 {
        peer.say(Frame::Receipt {
            id,
            end: End::Acked,
        })
        .await;
        assert_eq!(peer.hear().await, Frame::Confirmed { id });
    }
    until_sent(&mut api, &request, Sent::Acked).await;
}

#[tokio::test]
async fn only_what_the_machine_signed_itself_arrives() {
    let one = Computer::new().await;
    let mut peer = Peer::of(&one).await;
    let mut web = one.session("/src/web").await;
    let another = SigningKey::generate();
    for signs in [&another, &another] {
        let message = peer.message(signs, "handed on");
        let id = id_of(&message);
        peer.say(message).await;
        let reason = Refusal::BadSignature;
        assert_eq!(peer.hear().await, Frame::Refused { id, reason });
    }
    let message = peer.message(&peer.signs, "its own");
    let id = id_of(&message);
    peer.say(message).await;
    assert_eq!(peer.hear().await, Frame::Accepted { id });
    let arrived = arrived(&mut web).await;
    assert_eq!(arrived.len(), 1);
    assert_eq!(arrived[0].text.as_str(), "its own");
}

/// Somebody could pass on what a machine wrote to them, and it would seem written to this one.
#[tokio::test]
async fn a_message_that_was_written_to_another_machine_does_not_arrive() {
    let one = Computer::new().await;
    let mut peer = Peer::of(&one).await;
    let mut web = one.session("/src/web").await;
    let node = std::mem::replace(&mut peer.node, SigningKey::generate().machine_key());
    let message = peer.message(&peer.signs, "for another");
    peer.node = node;
    let id = id_of(&message);
    peer.say(message).await;
    let reason = Refusal::BadSignature;
    assert_eq!(peer.hear().await, Frame::Refused { id, reason });
    assert!(arrived_now(&mut web).await.is_empty());
}

/// Its messages would pass for those from here.
#[tokio::test]
async fn a_machine_that_has_our_own_signing_key_is_not_paired() {
    let one = Computer::new().await;
    let own = fs::read(one.folders.config.join("signing.key")).unwrap();
    let signs = SigningKey::from_bytes(&own.try_into().unwrap());
    assert_eq!(signs.machine_key(), one.status().await.machine);
    let (code, _inviting) = one.invite("laptop").await;
    let code: Code = code.as_str().parse().unwrap();
    let joined = bark_link::join(&LinkSecret::generate(), &signs, own_address(), &code).await;
    assert_eq!(joined.err(), Some(bark_link::JoinError::Refused));
    assert_eq!(one.paired().await, []);
}

#[tokio::test]
async fn a_message_for_a_full_mailbox_goes_again_once_there_is_room() {
    let (one, mut other) = paired().await;
    let config = format!("listen = \"{}\"\nmailbox_max_messages = 1", other.at);
    fs::write(other.folders.config.join("config.toml"), config).unwrap();
    other.stop().await;
    other.start().await;
    let mut web = other.session("/src/web").await;
    let mut api = one.session("/src/api").await;
    let first = send_to("web@laptop", MessageId::random(), "one");
    let second = send_to("web@laptop", MessageId::random(), "two");
    state(&mut api, &first).await;
    state(&mut api, &second).await;
    let arrived_first = arrived(&mut web).await;
    assert_eq!(arrived_first.len(), 1);

    let id = arrived_first[0].id;
    let acked = ask(&mut web, Request::Ack(vec![id])).await;
    assert_eq!(acked, Reply::Acked(vec![Acked::Now]));
    let so = async {
        loop {
            if let Reply::Inbox { page, .. } = ask(&mut web, Request::Inbox { after: 0 }).await
                && page
                    .messages
                    .iter()
                    .any(|it| it.message.text.as_str() == "two")
            {
                return;
            }
            sleep(Duration::from_millis(50)).await;
        }
    };
    timeout(LONG, so).await.expect("it was not offered again");
}

#[tokio::test]
async fn a_machine_that_reads_nothing_holds_up_nobody_here() {
    let one = Computer::new().await;
    // It never reads.
    let _peer = Peer::of(&one).await;
    let mut api = one.session("/src/api").await;
    let text = "x".repeat(200 * 1024);
    for number in 0..20 {
        let request = send_to(&format!("s{number}@raw"), MessageId::random(), &text);
        let quick = timeout(Duration::from_secs(1), state(&mut api, &request)).await;
        assert!(quick.is_ok(), "message {number} waited");
    }
    for _ in 0..10 {
        let quick = timeout(Duration::from_millis(500), one.status()).await;
        assert!(quick.is_ok(), "the status waited");
        sleep(Duration::from_millis(100)).await;
    }
}

#[tokio::test]
async fn a_message_that_a_full_mailbox_refused_waits_before_it_goes_again() {
    let one = Computer::new().await;
    let mut peer = Peer::of(&one).await;
    let mut api = one.session("/src/api").await;
    state(&mut api, &send_to("web@raw", MessageId::random(), "hello")).await;
    let id = id_of(&peer.hear().await);
    let reason = Refusal::MailboxFull;
    peer.say(Frame::Refused { id, reason }).await;
    let soon = timeout(Duration::from_secs(3), peer.connection.receive()).await;
    assert!(soon.is_err(), "it came again at once: {soon:?}");
    let again = timeout(LONG, peer.connection.receive()).await;
    assert_eq!(id_of(&again.expect("it never came again").unwrap()), id);
}

impl Peer {
    /// The node has more to send than this machine takes without reading.
    async fn reads_nothing(&mut self, computer: &Computer) {
        let mut api = computer.session("/src/api").await;
        let text = "x".repeat(200 * 1024);
        for number in 0..16 {
            let request = send_to(&format!("s{number}@raw"), MessageId::random(), &text);
            state(&mut api, &request).await;
        }
        sleep(Duration::from_millis(500)).await;
    }

    /// Messages that the node accepts, and answers.
    async fn sends(&mut self, many: usize) {
        for number in 0..many {
            let message = self.message(&self.signs, &number.to_string());
            self.say(message).await;
        }
        sleep(Duration::from_millis(500)).await;
    }
}

#[tokio::test]
async fn a_machine_that_reads_slowly_keeps_its_connection_while_64_frames_wait() {
    let one = Computer::new().await;
    drop(one.session("/src/web").await);
    let mut peer = Peer::of(&one).await;
    peer.reads_nothing(&one).await;
    peer.sends(30).await;
    let mut accepted = 0;
    while accepted < 30 {
        if let Frame::Accepted { .. } = peer.hear().await {
            accepted += 1;
        }
    }
}

#[tokio::test]
async fn a_machine_that_reads_nothing_loses_its_connection_at_once() {
    let one = Computer::new().await;
    drop(one.session("/src/web").await);
    let mut peer = Peer::of(&one).await;
    peer.reads_nothing(&one).await;
    peer.sends(100).await;
    // What reached this machine before the end is still read: at most what fits in its window, and
    // nothing of what waited to be sent.
    let read_all = async {
        let mut messages = 0;
        while let Ok(frame) = peer.connection.receive().await {
            if let Frame::Message { .. } = frame {
                messages += 1;
            }
        }
        messages
    };
    let messages = timeout(DEADLINE, read_all)
        .await
        .expect("the connection stayed");
    assert!(messages < 4, "{messages}");
}

#[tokio::test]
async fn a_machine_that_hands_on_messages_leaves_one_line_in_the_log() {
    let one = Computer::new().await;
    // Other tests in this process may write to it too, so only lines about this machine count.
    log_to_file(&one.folders);
    let mut peer = Peer::of(&one).await;
    let key = peer.signs.machine_key().to_string();
    let lines = || {
        let log = fs::read_to_string(one.folders.log()).unwrap_or_default();
        log.lines()
            .filter(|line| line.contains(&key) && line.contains("handed over"))
            .count()
    };
    // Refused for another reason: no line.
    let message = peer.message_to("nobody", &peer.signs, "hello");
    let id = id_of(&message);
    peer.say(message).await;
    let reason = Refusal::UnknownRecipient;
    assert_eq!(peer.hear().await, Frame::Refused { id, reason });
    assert_eq!(lines(), 0);

    let another = SigningKey::generate();
    for _ in 0..3 {
        let message = peer.message(&another, "handed on");
        peer.say(message).await;
        assert!(matches!(peer.hear().await, Frame::Refused { .. }));
    }
    assert_eq!(lines(), 1);
}

/// A hook names each pairing once, or an agent that never opens its inbox hears it with every prompt. The
/// inbox still has them all.
#[tokio::test]
async fn a_hook_names_each_pairing_once_and_the_inbox_keeps_it() {
    let (one, other) = two().await;
    let mut web = one.session("/src/web").await;
    let (code, mut inviting) = one.invite("laptop").await;
    other.join(&code, "desk").await;
    ask(&mut inviting, Request::Invited).await;
    let session = std::os::unix::process::parent_id().cast_signed();
    let hears = async |says_heard: bool| {
        let mut hook = one.client().await;
        let pairings = at_prompt(&mut hook).await.pairings;
        if says_heard {
            assert_eq!(ask(&mut hook, Request::Heard).await, Reply::Noted);
        }
        pairings
    };
    let named = async || hears(true).await;
    let laptop: bark_node::MachineName = "laptop".parse().unwrap();
    // Without a word that the answer came, it may have been lost.
    assert_eq!(hears(false).await, [(Change::Paired, laptop.clone())]);
    assert_eq!(named().await, [(Change::Paired, laptop.clone())]);
    assert_eq!(named().await, []);
    let unpair = Request::Unpair(laptop.clone());
    assert_eq!(one.ask(unpair).await, Reply::Unpaired);
    assert_eq!(named().await, [(Change::Unpaired, laptop.clone())]);
    assert_eq!(named().await, []);
    // After a `/clear` the agent knows nothing of it any more. Its hooks tell the new conversation.
    let all = [(Change::Paired, laptop.clone()), (Change::Unpaired, laptop)];
    for (conversation, expected) in [("two", &all[..]), ("two", &[]), ("three", &all[..])] {
        let wait = Request::Wait {
            session,
            conversation: Some(conversation.into()),
            says_heard: false,
        };
        let mut hook = one.client().await;
        // Nothing wakes it.
        let waits = timeout(Duration::from_millis(200), hook.ask(&wait)).await;
        assert!(waits.is_err(), "{waits:?}");
        assert_eq!(named().await, expected, "{conversation}");
        assert_eq!(named().await, []);
    }
    let Reply::Inbox { pairings, .. } = ask(&mut web, Request::Inbox { after: 0 }).await else {
        panic!("not an inbox");
    };
    let changes: Vec<_> = pairings.iter().map(|news| news.change).collect();
    assert_eq!(changes, [Change::Paired, Change::Unpaired]);
}

/// The hook for Antigravity does not name pairings, and never says that it did. So they are new at each of its prompts,
/// and what was listed before must not come along each time.
#[tokio::test]
async fn a_pairing_that_no_hook_names_does_not_repeat_what_was_listed_before() {
    let (one, other) = two().await;
    // The hook speaks for the newest session of this process.
    let mut api = one.session("/src/api").await;
    let mut web = one.session("/src/web").await;
    let sent = send_to("web", MessageId::random(), "hello");
    assert_eq!(state(&mut api, &sent).await, Sent::Delivered);
    let Reply::Inbox { page, .. } = ask(&mut web, Request::Inbox { after: 0 }).await else {
        panic!("not an inbox");
    };
    assert_eq!(page.messages.len(), 1);
    let (code, mut inviting) = one.invite("laptop").await;
    other.join(&code, "desk").await;
    ask(&mut inviting, Request::Invited).await;
    for listed in [1, 0, 0] {
        let unread = at_prompt(&mut one.client().await).await;
        assert_eq!((unread.pairings.len(), unread.listed), (1, listed));
    }
}

/// Each of them has an agent of its own.
#[tokio::test]
async fn each_session_in_one_process_hears_once_of_a_pairing() {
    let (one, other) = two().await;
    let _first = one.session_in("/src/web", Some("1")).await;
    let _second = one.session_in("/src/web", Some("2")).await;
    let (code, mut inviting) = one.invite("laptop").await;
    other.join(&code, "desk").await;
    ask(&mut inviting, Request::Invited).await;
    for (conversation, expected) in [("1", 1), ("1", 0), ("2", 1), ("2", 0), ("1", 0)] {
        let mut hook = one.client().await;
        let unread = at_prompt_of(&mut hook, Some(conversation)).await;
        assert_eq!(unread.pairings.len(), expected, "{conversation}");
        assert_eq!(ask(&mut hook, Request::Heard).await, Reply::Noted);
    }
}

/// What a hook of the test's session hears now, on this connection.
async fn at_prompt(hook: &mut Client) -> Unread {
    at_prompt_of(hook, None).await
}

async fn at_prompt_of(hook: &mut Client, conversation: Option<&str>) -> Unread {
    let unread = Request::Unread {
        session: std::os::unix::process::parent_id().cast_signed(),
        conversation: conversation.map(Into::into),
    };
    match ask(hook, unread).await {
        Reply::Unread(unread) => unread,
        other => panic!("{other:?}"),
    }
}

async fn unread(computer: &Computer) -> Vec<(String, usize)> {
    at_prompt(&mut computer.client().await).await.from
}

async fn inbox_labels(client: &mut Client) -> Vec<(MachineKey, bark_node::MachineName)> {
    match ask(client, Request::Inbox { after: 0 }).await {
        Reply::Inbox { labels, .. } => labels,
        other => panic!("{other:?}"),
    }
}

#[tokio::test]
async fn a_session_on_another_machine_is_named_with_the_label_of_its_machine() {
    let one = Computer::new().await;
    let mut web = one.session("/src/web").await;
    let mut peer = Peer::of(&one).await;
    let said = async |peer: &mut Peer| {
        let message = peer.message(&peer.signs, "hello");
        peer.say(message).await;
        assert!(matches!(peer.hear().await, Frame::Accepted { .. }));
    };
    said(&mut peer).await;
    assert_eq!(unread(&one).await, [("api@raw".to_owned(), 1)]);
    let raw = (peer.signs.machine_key(), "raw".parse().unwrap());
    assert_eq!(inbox_labels(&mut web).await, [raw]);

    // What came before the pairing ended stays, and has no address to answer.
    said(&mut peer).await;
    let unpaired = ask(
        &mut one.client().await,
        Request::Unpair("raw".parse().unwrap()),
    )
    .await;
    assert_eq!(unpaired, Reply::Unpaired);
    let nowhere = "api on a machine that is not paired any more".to_owned();
    assert_eq!(unread(&one).await, [(nowhere, 1)]);
    assert_eq!(inbox_labels(&mut web).await, []);
}

/// Each message that waits may be from another machine, and the reader needs the name of every one.
#[tokio::test]
async fn the_machines_of_all_messages_that_wait_are_named() {
    let one = Computer::new().await;
    let mut web = one.session("/src/web").await;
    let mut named = HashSet::new();
    for label in ["laptop", "desk"] {
        let mut peer = Peer::named(&one, label).await;
        let message = peer.message(&peer.signs, "hello");
        peer.say(message).await;
        assert!(matches!(peer.hear().await, Frame::Accepted { .. }));
        named.insert((peer.signs.machine_key(), label.parse().unwrap()));
    }
    assert_eq!(arrived_now(&mut web).await.len(), 2);
    let labels: HashSet<_> = inbox_labels(&mut web).await.into_iter().collect();
    assert_eq!(labels, named);
}

/// A notice says to whom a message did not go, also when no message from there waits.
#[tokio::test]
async fn the_machine_of_a_notice_is_named_with_its_label() {
    let (one, other) = paired().await;
    let mut api = one.session("/src/api").await;
    let request = send_to("nobody@laptop", MessageId::random(), "hello");
    state(&mut api, &request).await;
    until_sent(&mut api, &request, Sent::Refused).await;
    assert_eq!(arrived_now(&mut api).await, []);
    let laptop = other.status().await.machine;
    assert_eq!(notices(&mut api).await[0].to_machine, laptop);
    let named = (laptop, "laptop".parse().unwrap());
    assert_eq!(inbox_labels(&mut api).await, [named]);
}

/// The machines that wrote what is passed on are named too, however deep in the chain: without that, a
/// reader is told that they are not paired.
#[tokio::test]
async fn the_authors_inside_a_forward_are_named_with_the_labels_of_their_machines() {
    let (desk, laptop) = paired().await;
    let phone = Computer::new().await;
    pair_as(&phone, &desk, ["desk", "phone"]).await;
    pair_as(&phone, &laptop, ["laptop", "phone"]).await;
    let mut api = desk.session("/src/api").await;
    let (mut ops, mut db) = (
        laptop.session("/src/ops").await,
        laptop.session("/src/db").await,
    );
    let mut web = phone.session("/src/web").await;
    let known = |machine: MachineKey, label: &str| (machine, label.parse().unwrap());
    let desk_key = desk.status().await.machine;
    let laptop = known(laptop.status().await.machine, "laptop");
    let desk = known(desk_key, "desk");
    // What waits for web, passed on by the laptop, and whom web hears of by name.
    let reads = async |web: &mut Client, sender: &mut Client, passed: Request| {
        state(sender, &passed).await;
        until_sent(sender, &passed, Sent::Delivered).await;
        let got = arrived(web).await.remove(0);
        assert!(got.clone().verify().is_ok());
        let labels: HashSet<_> = inbox_labels(web).await.into_iter().collect();
        (got, labels)
    };
    let ends = async |web: &mut Client, id: MessageId| {
        let acked = ask(web, Request::Ack(vec![id])).await;
        assert_eq!(acked, Reply::Acked(vec![Acked::Now]));
    };

    let first = MessageId::random();
    state(&mut api, &send_to("ops@laptop", first, "the tests pass")).await;
    arrived(&mut ops).await;
    let both = HashSet::from([desk, laptop.clone()]);
    let once = forward_to("web@phone", first, "see what api says");
    let (got, named) = reads(&mut web, &mut ops, once).await;
    assert_eq!(got.hops(), 1);
    assert_eq!(named, both);
    ends(&mut web, got.id).await;

    // One deeper: the laptop is both around it and between.
    state(&mut ops, &forward_to("db", first, "for you too")).await;
    let held = arrived(&mut db).await.remove(0).id;
    let twice = forward_to("web@phone", held, "this came to me");
    let (got, named) = reads(&mut web, &mut db, twice).await;
    assert_eq!(got.hops(), 2);
    assert_eq!(named, both);

    // An author whose machine is not paired any more has no name here, though its text is here still.
    let unpair = Request::Unpair("desk".parse().unwrap());
    let unpaired = ask(&mut phone.client().await, unpair).await;
    assert_eq!(unpaired, Reply::Unpaired);
    assert_eq!(inbox_labels(&mut web).await, vec![laptop.clone()]);
    ends(&mut web, got.id).await;

    // One that this machine wrote itself needs none.
    let own = MessageId::random();
    state(&mut web, &send_to("ops@laptop", own, "mine")).await;
    let back = async {
        while !arrived_now(&mut ops).await.iter().any(|it| it.id == own) {
            sleep(Duration::from_millis(20)).await;
        }
    };
    timeout(DEADLINE, back).await.expect("it did not arrive");
    let back = forward_to("web@phone", own, "you wrote this");
    let (_, named) = reads(&mut web, &mut ops, back).await;
    assert_eq!(named, HashSet::from([laptop]));
}

/// The label may name another machine by now. The agent may know the label only from that listing.
#[tokio::test]
async fn a_reply_to_a_machine_that_is_not_paired_any_more_does_not_go_to_the_next_one_of_that_name()
{
    let one = Computer::new().await;
    let mut web = one.session("/src/web").await;
    let mut before = Peer::of(&one).await;
    let message = before.message(&before.signs, "hello");
    let id = id_of(&message);
    before.say(message).await;
    assert!(matches!(before.hear().await, Frame::Accepted { .. }));
    arrived(&mut web).await;
    let unpaired = ask(
        &mut one.client().await,
        Request::Unpair("raw".parse().unwrap()),
    )
    .await;
    assert_eq!(unpaired, Reply::Unpaired);
    drop(before);
    let _now = Peer::of(&one).await;

    let reply = answer_to("api@raw", id, "for the one before");
    let why = why(ask(&mut web, reply).await);
    assert!(why.contains("not paired any more"), "{why}");
}

/// Only a machine that copied the id can do this. The agent hears why, and can send without it.
#[tokio::test]
async fn a_reply_to_an_id_of_two_machines_that_goes_to_neither_is_refused() {
    let one = Computer::new().await;
    let mut web = one.session("/src/web").await;
    let _db = one.session("/src/db").await;
    let (id, alone) = (MessageId::random(), MessageId::random());
    let mut peers = Vec::new();
    for label in ["raw", "odd"] {
        let mut peer = Peer::named(&one, label).await;
        let message = peer.message_as(id, "web", &peer.signs, label);
        peer.say(message).await;
        assert!(matches!(peer.hear().await, Frame::Accepted { .. }));
        peers.push(peer);
    }
    let message = peers[0].message_as(alone, "web", &peers[0].signs, "alone");
    peers[0].say(message).await;
    assert!(matches!(peers[0].hear().await, Frame::Accepted { .. }));
    // Paired, but it wrote neither.
    let _zed = Peer::named(&one, "zed").await;
    let listed = ask(&mut web, Request::Inbox { after: 0 }).await;
    let count = match &listed {
        Reply::Inbox { page, .. } => page.messages.len(),
        other => panic!("{other:?}"),
    };
    assert_eq!(count, 3);

    let reply = |to, id| answer_to(to, id, "which one?");
    for to in ["db", "api@zed"] {
        let why = why(ask(&mut web, reply(to, id)).await);
        assert!(
            why.starts_with("2 messages listed to you have that id"),
            "{why}"
        );
    }
    // To one of them, or with only one such message wherever it goes (D6), it ends it.
    for (to, id) in [("api@odd", id), ("db", alone)] {
        match ask(&mut web, reply(to, id)).await {
            Reply::Sent { answered, .. } => assert_eq!(answered, Some(Acked::Now)),
            other => panic!("{other:?}"),
        }
    }
}

/// After a dial that failed, the node waits before the next one, up to a minute. A new message for
/// that machine does not wait.
#[tokio::test]
async fn a_new_message_dials_at_once() {
    use iroh::endpoint::presets;
    use iroh::{Endpoint, RelayMode, SecretKey};
    // At first it speaks another version, so the node waits a minute before it asks again.
    let theirs = LinkSecret::generate();
    let newer = Endpoint::builder(presets::Minimal)
        .relay_mode(RelayMode::Disabled)
        .secret_key(SecretKey::from_bytes(&theirs.to_bytes()))
        .alpns(vec![b"bark/6".to_vec()])
        .bind_addr((own_address().ip(), 0))
        .unwrap()
        .bind()
        .await
        .unwrap();
    let at = newer.bound_sockets()[0];
    let answers = tokio::spawn({
        let newer = newer.clone();
        async move {
            while let Some(incoming) = newer.accept().await {
                let _ = incoming.await;
            }
        }
    });
    let mut one = Computer::off();
    one.listens_on(&one.at.to_string());
    let node = {
        let key = store_key(&one.folders, None).unwrap();
        let own = bark_node::signing_key(&one.folders, None)
            .unwrap()
            .machine_key();
        let node = bark_node::link_secret(&one.folders, None, false)
            .unwrap()
            .key();
        let mut store = Store::open(&one.folders.database(), &key).await.unwrap();
        let partner = bark_store::Partner {
            machine: SigningKey::generate().machine_key(),
            link: *theirs.key().as_bytes(),
            address: at,
        };
        store
            .pair(&own, &"newer".parse().unwrap(), &partner)
            .await
            .unwrap();
        store.close().await.unwrap();
        node
    };
    one.start().await;
    let mut api = one.session("/src/api").await;
    let so = async {
        loop {
            if let Some(why) = one.paired().await[0].why.clone() {
                return why;
            }
            sleep(Duration::from_millis(20)).await;
        }
    };
    let why = timeout(DEADLINE, so).await.expect("it never dialled");
    // After any other failure it would dial again by itself within a few seconds.
    assert!(why.contains("another version"), "{why}");

    // Now it speaks this one.
    answers.abort();
    let _ = answers.await;
    newer.close().await;
    drop(newer);
    until_free(at).await;
    let mut link = Link::open(&theirs, at, [(node, one.at)]).await.unwrap();
    let request = send_to("web@newer", MessageId::random(), "hello");
    assert_eq!(state(&mut api, &request).await, Sent::Queued);
    let dialled = timeout(Duration::from_secs(3), link.accept()).await;
    let connection = dialled.expect("it waited").unwrap();
    assert_eq!(connection.peer(), node);
}

/// A machine that runs a newer bark answers, but cannot talk to this one. The user hears why, and its
/// messages wait.
#[tokio::test]
async fn a_machine_that_speaks_another_version_is_reported() {
    use iroh::endpoint::presets;
    use iroh::{Endpoint, RelayMode, SecretKey};
    let secret = SecretKey::generate();
    let newer = Endpoint::builder(presets::Minimal)
        .relay_mode(RelayMode::Disabled)
        .secret_key(secret.clone())
        .alpns(vec![b"bark/6".to_vec()])
        .bind_addr((own_address().ip(), 0))
        .unwrap()
        .bind()
        .await
        .unwrap();
    let at = newer.bound_sockets()[0];
    let answers = tokio::spawn(async move {
        while let Some(incoming) = newer.accept().await {
            let _ = incoming.await;
        }
    });
    let mut one = Computer::off();
    one.listens_on(&one.at.to_string());
    {
        let key = store_key(&one.folders, None).unwrap();
        let own = bark_node::signing_key(&one.folders, None)
            .unwrap()
            .machine_key();
        bark_node::link_secret(&one.folders, None, false).unwrap();
        let mut store = Store::open(&one.folders.database(), &key).await.unwrap();
        let partner = bark_store::Partner {
            machine: SigningKey::generate().machine_key(),
            link: *secret.public().as_bytes(),
            address: at,
        };
        let label = "newer".parse().unwrap();
        store.pair(&own, &label, &partner).await.unwrap();
        store.close().await.unwrap();
    }
    one.start().await;
    let mut api = one.session("/src/api").await;
    let request = send_to("web@newer", MessageId::random(), "hello");
    assert_eq!(state(&mut api, &request).await, Sent::Queued);
    let so = async {
        loop {
            if let Some(why) = one.paired().await[0].why.clone() {
                return why;
            }
            sleep(Duration::from_millis(20)).await;
        }
    };
    let why = timeout(DEADLINE, so).await.expect("it never said why");
    assert!(why.contains("protocol"), "{why}");
    assert_eq!(state(&mut api, &request).await, Sent::Queued);
    answers.abort();
}

/// Asks again and again while a machine keeps the node busy: until `over`, and twenty times more, for
/// what the node still has to work off then. Fails as soon as the node held this session up: when three
/// answers or more took over 200 ms, and they were a fifth of the time. One late answer says only how
/// busy the computer is. And it is their time that counts, not their number: a node that serves nobody
/// for a while gives one late answer, and many quick ones after it.
///
/// So this catches a node that waits for a machine: with 300 ms on each thing a machine does, it fails
/// in a few seconds. It does not catch a node that only got slower: with 100 ms it passes. A lower mark
/// than 200 ms would fail good code on a busy computer, where the middle answer takes 70 ms.
async fn asks_until(over: &Cell<bool>, api: &mut Client, pause: Duration) {
    let (began, mut late, mut waited) = (std::time::Instant::now(), 0, Duration::ZERO);
    let mut after = 0;
    while after < 20 {
        let asked = std::time::Instant::now();
        ask(api, Request::Inbox { after: 0 }).await;
        if asked.elapsed() > Duration::from_millis(200) {
            late += 1;
            waited += asked.elapsed();
        }
        let whole = began.elapsed();
        assert!(
            late < 3 || waited * 5 < whole,
            "the session waited {waited:?} of {whole:?} for {late} late answers"
        );
        after += usize::from(over.get());
        sleep(pause).await;
    }
}

/// Each new connection takes the place of the one before. Sessions here do not wait for that.
#[tokio::test]
async fn a_machine_that_connects_again_and_again_holds_up_nobody_here() {
    let one = Computer::new().await;
    let mut web = one.session("/src/web").await;
    let peer = Peer::of(&one).await;
    let message = peer.message(&peer.signs, "still here");
    let Peer {
        link,
        connection,
        node_link,
        ..
    } = peer;
    // Its own dial stays only once the node's is closed: the two would cross otherwise.
    drop(connection);
    let over = Cell::new(false);
    let flood = async {
        let mut last = None;
        let mut connected = 0;
        for _ in 0..100 {
            if let Ok(connection) = link.connect(node_link).await {
                last = Some(connection);
                connected += 1;
            }
        }
        over.set(true);
        (connected, last)
    };
    let mut api = one.session("/src/api").await;
    let asking = asks_until(&over, &mut api, Duration::from_millis(5));
    let ((connected, last), ()) = tokio::join!(flood, asking);
    assert!(connected > 90, "{connected}");
    // It still works, on the last connection.
    let mut last = last.unwrap();
    last.send(&message).await.unwrap();
    let heard = timeout(DEADLINE, last.receive()).await.unwrap().unwrap();
    assert!(matches!(heard, Frame::Accepted { .. }), "{heard:?}");
    assert_eq!(arrived(&mut web).await.len(), 1);
}

fn forward_to(to: &str, held: MessageId, comment: &str) -> Request {
    Request::Send {
        to: vec![(to.parse().unwrap(), MessageId::random())],
        text: Text::from(comment),
        content_type: None,
        in_reply_to: None,
        forward: Some(held),
        no_hurry: false,
        quiet: Vec::new(),
    }
}

/// Each machine takes chains only as deep as its own setting. What it refuses ends there, and its
/// sender hears why.
#[tokio::test]
async fn a_machine_takes_forwards_only_as_deep_as_its_own_setting() {
    let mut one = Computer::off();
    one.listens_on(&one.at.to_string());
    one.start().await;
    let mut other = Computer::off();
    other.configure(&other.at.to_string(), "forward_hops_max = 1");
    other.start().await;
    pair(&one, &other).await;
    let (mut api, mut web, mut db) = (
        one.session("/src/api").await,
        one.session("/src/web").await,
        one.session("/src/db").await,
    );
    let mut ops = other.session("/src/ops").await;
    let first = MessageId::random();
    state(&mut api, &send_to("web", first, "the tests pass")).await;
    let original = arrived(&mut web).await.remove(0);

    let once = forward_to("ops@laptop", first, "see what api says");
    state(&mut web, &once).await;
    until_sent(&mut web, &once, Sent::Delivered).await;
    let there = arrived(&mut ops).await.remove(0);
    assert_eq!(there.forward.as_deref(), Some(&original));
    assert_eq!(there.from_machine, one.status().await.machine);

    let local = forward_to("db", first, "and to you");
    state(&mut web, &local).await;
    let held = arrived(&mut db).await.remove(0).id;
    let twice = forward_to("ops@laptop", held, "this came to me");
    state(&mut db, &twice).await;
    until_sent(&mut db, &twice, Sent::Refused).await;
    let notices = notices(&mut db).await;
    assert_eq!(notices.len(), 1, "{notices:?}");
    assert_eq!(notices[0].reason, Some(Refusal::TooDeep.into()));
    assert_eq!(arrived_now(&mut ops).await.len(), 1);
}

/// A paired machine that passes on what was not written to it, or a chain deeper than any machine
/// takes, hears exactly why. Neither is a wrong signature, which would say that it is somebody else.
#[tokio::test]
async fn a_forward_that_breaks_the_rules_of_a_chain_is_refused_for_what_it_breaks() {
    let one = Computer::new().await;
    let mut peer = Peer::of(&one).await;
    let mut web = one.session("/src/web").await;
    let (stranger, elsewhere) = (SigningKey::generate(), SigningKey::generate());
    let draft = |from: &str, to_machine: MachineKey, text: &str| Draft {
        id: MessageId::random(),
        from: from.parse().unwrap(),
        from_id: None,
        to: "web".parse().unwrap(),
        to_machine,
        in_reply_to: None,
        depth: 0,
        broadcast: None,
        no_hurry: false,
        sent_at_ms: 0,
        content_type: None,
        text: Text::from(text),
    };
    let frame = |signed: bark_proto::Verified| Frame::Message {
        expires_in: Duration::from_secs(60),
        signed: Box::new(signed.into_message()),
    };
    let (raw, node) = (peer.signs.machine_key(), peer.node);

    // Written to another machine than the one that passes it on.
    let theirs = stranger.sign(draft("ops", elsewhere.machine_key(), "not yours"));
    let forward = peer
        .signs
        .forward(draft("api", node, "see"), theirs.into_message());
    let id = forward.message().id;
    peer.say(frame(forward)).await;
    let reason = Refusal::NotTheirs;
    assert_eq!(peer.hear().await, Frame::Refused { id, reason });

    // Deeper than any machine takes: that is looked at before anything else.
    let mut chain = peer.signs.sign(draft("api", raw, "0")).into_message();
    for hop in 1..=HOPS_MAX + 1 {
        let next = draft(
            "api",
            if hop > HOPS_MAX { node } else { raw },
            &hop.to_string(),
        );
        chain = peer.signs.forward(next, chain).into_message();
    }
    let deep = Frame::Message {
        expires_in: Duration::from_secs(60),
        signed: Box::new(chain),
    };
    let id = id_of(&deep);
    peer.say(deep).await;
    let reason = Refusal::TooDeep;
    assert_eq!(peer.hear().await, Frame::Refused { id, reason });
    assert!(arrived_now(&mut web).await.is_empty());
}

/// Between two machines, and back to the machine that wrote it first: every signature still holds.
#[tokio::test]
async fn a_forward_goes_back_to_the_machine_that_wrote_it_first() {
    let (one, other) = paired().await;
    let (mut api, mut db) = (one.session("/src/api").await, one.session("/src/db").await);
    let mut web = other.session("/src/web").await;
    let first = MessageId::random();
    let request = send_to("web@laptop", first, "the tests pass");
    state(&mut api, &request).await;
    let original = arrived(&mut web).await.remove(0);

    let back = forward_to("db@desk", first, "this is from your machine");
    state(&mut web, &back).await;
    until_sent(&mut web, &back, Sent::Delivered).await;
    let got = arrived(&mut db).await.remove(0);
    assert!(got.clone().verify().is_ok());
    assert_eq!(got.from_machine, other.status().await.machine);
    assert_eq!(got.forward.as_deref(), Some(&original));
    assert_eq!(original.from_machine, one.status().await.machine);
}

/// Many machines with the one code at the same moment. The first one uses it up, and the others are
/// turned away for that reason, not because the label is taken.
#[tokio::test]
async fn of_many_machines_that_race_with_one_code_one_is_paired() {
    let one = Computer::new().await;
    let (code, mut inviting) = one.invite("laptop").await;
    let code: Code = code.as_str().parse().unwrap();
    let mut racing = tokio::task::JoinSet::new();
    for _ in 0..8 {
        let code = code.clone();
        racing.spawn(async move {
            let (secret, signs) = (LinkSecret::generate(), SigningKey::generate());
            let joined = bark_link::join(&secret, &signs, own_address(), &code).await;
            (signs.machine_key(), joined)
        });
    }
    let mut won = Vec::new();
    while let Some(raced) = racing.join_next().await {
        match raced.unwrap() {
            (key, Ok(joined)) => won.push((key, joined)),
            (_, Err(why)) => assert_eq!(why, bark_link::JoinError::Refused),
        }
    }
    assert_eq!(won.len(), 1);
    let (key, joined) = won.remove(0);
    let paired = one.paired().await;
    assert_eq!(paired.len(), 1);
    assert_eq!(paired[0].key, key);

    // The port is open until the first one confirms, so all of them were heard.
    let Reply::NotYet(why) = ask(&mut inviting, Request::Invited).await else {
        panic!("nobody was turned away");
    };
    assert_eq!(
        why,
        "another machine tried the code too, and was turned away"
    );
    joined.confirm().await;
    let invited = ask(&mut inviting, Request::Invited).await;
    assert!(
        matches!(invited, Reply::Paired { key: paired, .. } if paired == key),
        "{invited:?}"
    );
}

fn mailbox() -> MailboxId {
    "01890a5d-ac96-774b-bcce-b302099a8057".parse().unwrap()
}

/// Whose name belongs to another mailbox now, of these on the machine `of`.
async fn new_owners(client: &mut Client, of: &[(MachineKey, &str, MailboxId)]) -> Vec<String> {
    let of = of.iter();
    let of = of.map(|(machine, name, id)| (*machine, name.parse().unwrap(), *id));
    match ask(client, Request::NewOwners(of.collect())).await {
        Reply::NewOwners(all) => all
            .into_iter()
            .map(|(_, name, _)| name.to_string())
            .collect(),
        other => panic!("{other:?}"),
    }
}

/// What the paired machines say, as a session hears it.
async fn elsewhere(client: &mut Client) -> Vec<(String, Elsewhere)> {
    match ask(client, Request::Elsewhere).await {
        Reply::Elsewhere(machines) => machines
            .into_iter()
            .map(|(label, said)| (label.to_string(), said))
            .collect(),
        other => panic!("{other:?}"),
    }
}

fn says(sessions: &[(&str, Presence)], more: u32) -> Elsewhere {
    let sessions = sessions.iter();
    let sessions = sessions.map(|(name, presence)| (name.parse().unwrap(), *presence));
    Elsewhere::Sessions {
        sessions: sessions.collect(),
        more,
    }
}

#[tokio::test]
async fn who_names_the_sessions_of_a_paired_machine() {
    let (one, mut other) = paired().await;
    one.until_connected(true).await;
    let mut api = one.session("/src/api").await;
    let laptop = |said| vec![("laptop".to_owned(), said)];
    assert_eq!(elsewhere(&mut api).await, laptop(says(&[], 0)));

    drop(other.session("/src/gone").await);
    let _web = other.session("/src/web").await;
    let expected = says(&[("web", Presence::Running), ("gone", Presence::Away)], 0);
    let so = async {
        while elsewhere(&mut api).await != laptop(expected.clone()) {
            sleep(Duration::from_millis(20)).await;
        }
    };
    timeout(DEADLINE, so).await.expect("it never said so");

    other.stop().await;
    one.until_connected(false).await;
    let since = Instant::now();
    let said = elsewhere(&mut api).await;
    assert_eq!(said, laptop(Elsewhere::NotConnected));
    assert!(
        since.elapsed() < Duration::from_millis(500),
        "it waits for nobody"
    );
}

/// A name is on a message for weeks, and its mailbox may have given it to another one since.
#[tokio::test]
async fn d23_a_paired_machine_says_which_mailbox_has_a_name_now() {
    let (one, other) = paired().await;
    one.until_connected(true).await;
    other.until_connected(true).await;
    let mut api = one.session("/src/api").await;
    let mut web = other.session("/src/web").await;
    state(&mut web, &send_to("api@desk", MessageId::random(), "hello")).await;
    let message = arrived(&mut api).await.remove(0);
    let id = message.from_id.expect("a mailbox has an id");
    let machine = message.from_machine;
    let Reply::Elsewhere(said) = ask(&mut api, Request::MailboxesElsewhere).await else {
        panic!("it did not say it");
    };
    let expected = Elsewhere::Mailboxes {
        mailboxes: vec![("web".parse().unwrap(), Presence::Running, id)],
        more: 0,
    };
    assert_eq!(said[0].1, expected);
    let web_then = [(machine, "web", id)];
    assert!(new_owners(&mut api, &web_then).await.is_empty());

    // Its name leads on. Nobody else has it, so there is nothing to say.
    ask(&mut web, Request::Rename("front".parse().unwrap())).await;
    assert!(new_owners(&mut api, &web_then).await.is_empty());
    let mut next = other.session("/other/db").await;
    let renamed = ask(&mut next, Request::Rename("web".parse().unwrap())).await;
    assert_eq!(renamed, Reply::Renamed(Renamed::Done));
    assert_eq!(new_owners(&mut api, &web_then).await, ["web"]);
    assert!(
        new_owners(&mut api, &[(machine, "front", id)])
            .await
            .is_empty()
    );
}

/// Nothing is claimed of a machine that does not say it, nor of one that nobody knows.
#[tokio::test]
async fn d23_a_machine_that_says_nothing_has_no_new_owners() {
    let one = Computer::new().await;
    let mut peer = Peer::of(&one).await;
    let (mut api, mut web) = (one.session("/src/api").await, one.session("/src/web").await);
    let (raw, own) = (peer.signs.machine_key(), one.status().await.machine);
    let others: MailboxId = "01890a5d-ac96-774b-bcce-b302099a8058".parse().unwrap();
    let since = Instant::now();
    // It is not asked when nobody wants to know it.
    assert_eq!(new_owners(&mut web, &[(own, "api", others)]).await, ["api"]);
    let unknown = SigningKey::generate().machine_key();
    assert!(
        new_owners(&mut web, &[(unknown, "api", others)])
            .await
            .is_empty()
    );
    assert!(since.elapsed() < Duration::from_millis(500));
    peer.hears_nothing().await;

    let asked = [(own, "web", others), (raw, "x", others), (raw, "y", others)];
    let asks = tokio::spawn(async move { (new_owners(&mut api, &asked).await, api) });
    assert_eq!(peer.hear().await, Frame::Who {});
    let (said, mut api) = asks.await.unwrap();
    assert_eq!(said, ["web"], "only what this machine knows");

    let asks = tokio::spawn(async move { new_owners(&mut api, &asked).await });
    assert_eq!(peer.hear().await, Frame::Who {});
    peer.say(Frame::Sessions {
        sessions: vec![("x".parse().unwrap(), Presence::Away, mailbox())],
        more: 7,
    })
    .await;
    assert_eq!(asks.await.unwrap(), ["web", "x"], "y may be among the 7");
}

#[tokio::test]
async fn a_machine_that_does_not_say_who_is_there_holds_up_only_those_who_ask() {
    let one = Computer::new().await;
    let mut peer = Peer::of(&one).await;
    let (mut api, mut web) = (one.session("/src/api").await, one.session("/src/web").await);
    let since = Instant::now();
    let asks = tokio::spawn(async move {
        let said = elsewhere(&mut api).await;
        (said, since.elapsed(), api)
    });
    assert_eq!(peer.hear().await, Frame::Who {});
    // Others are served meanwhile.
    ask(&mut web, Request::Inbox { after: 0 }).await;
    assert!(since.elapsed() < Duration::from_millis(500));
    let (said, after, mut api) = asks.await.unwrap();
    assert_eq!(said, [("raw".to_owned(), Elsewhere::Silent)]);
    assert!(after >= Duration::from_secs(1), "{after:?}");
    assert!(after < Duration::from_secs(3), "{after:?}");

    // Too late, so nobody waits for it. The next one asks again.
    let late = Frame::Sessions {
        sessions: vec![("late".parse().unwrap(), Presence::Listening, mailbox())],
        more: 0,
    };
    peer.say(late).await;
    // The node has read it when it answers what came after it.
    peer.say(Frame::Who {}).await;
    assert!(matches!(peer.hear().await, Frame::Sessions { .. }));
    let asks = tokio::spawn(async move { elsewhere(&mut api).await });
    assert_eq!(peer.hear().await, Frame::Who {});
    peer.say(Frame::Sessions {
        sessions: vec![("now".parse().unwrap(), Presence::Listening, mailbox())],
        more: 3,
    })
    .await;
    let said = asks.await.unwrap();
    assert_eq!(
        said,
        [("raw".to_owned(), says(&[("now", Presence::Listening)], 3))]
    );
}

/// Both hear the one answer, so asking often does not fill the connection.
#[tokio::test]
async fn a_machine_is_asked_once_for_all_who_wait() {
    let one = Computer::new().await;
    let mut peer = Peer::of(&one).await;
    let mut asking = tokio::task::JoinSet::new();
    for folder in ["/src/api", "/src/web", "/src/db"] {
        let mut client = one.session(folder).await;
        asking.spawn(async move { elsewhere(&mut client).await });
    }
    assert_eq!(peer.hear().await, Frame::Who {});
    peer.hears_nothing().await;
    peer.say(Frame::Sessions {
        sessions: vec![],
        more: 0,
    })
    .await;
    while let Some(said) = asking.join_next().await {
        assert_eq!(said.unwrap(), [("raw".to_owned(), says(&[], 0))]);
    }
}

#[tokio::test]
async fn at_most_100_sessions_are_named_either_way() {
    let one = Computer::new().await;
    let mut peer = Peer::of(&one).await;
    let mut running = Vec::new();
    for number in 0..SESSIONS_MAX + 2 {
        let session = one.session(&format!("/src/s{number}")).await;
        // The first two have no session any more, so they come last.
        if number > 1 {
            running.push(session);
        }
    }
    let so = async {
        loop {
            peer.say(Frame::Who {}).await;
            let Frame::Sessions { sessions, more } = peer.hear().await else {
                panic!("something else");
            };
            assert_eq!((sessions.len(), more), (SESSIONS_MAX, 2));
            if sessions.iter().all(|(_, it, _)| *it == Presence::Running) {
                break;
            }
        }
    };
    timeout(DEADLINE, so)
        .await
        .expect("the ones that run come first");

    let mut api = running.pop().unwrap();
    let asks = tokio::spawn(async move { elsewhere(&mut api).await });
    assert_eq!(peer.hear().await, Frame::Who {});
    let names = (0..SESSIONS_MAX + 5).map(|number| format!("x{number}").parse().unwrap());
    peer.say(Frame::Sessions {
        sessions: names
            .map(|name| (name, Presence::Listening, mailbox()))
            .collect(),
        more: u32::MAX - 1,
    })
    .await;
    let said = asks.await.unwrap();
    let Elsewhere::Sessions { sessions, more } = &said[0].1 else {
        panic!("{said:?}");
    };
    assert_eq!((sessions.len(), *more), (SESSIONS_MAX, u32::MAX));
}

/// What was asked over the old connection may be lost.
#[tokio::test]
async fn a_machine_that_connects_again_is_asked_again() {
    let one = Computer::new().await;
    let mut api = one.session("/src/api").await;
    let mut peer = Peer::of(&one).await;
    let asks = tokio::spawn(async move { elsewhere(&mut api).await });
    assert_eq!(peer.hear().await, Frame::Who {});
    let Peer {
        link,
        connection,
        node_link,
        ..
    } = peer;
    drop(connection);
    let mut again = link.connect(node_link).await.unwrap();
    let heard = timeout(DEADLINE, again.receive()).await.unwrap();
    assert_eq!(heard, Ok(Frame::Who {}));
    let answer = Frame::Sessions {
        sessions: vec![("web".parse().unwrap(), Presence::Running, mailbox())],
        more: 0,
    };
    again.send(&answer).await.unwrap();
    let said = asks.await.unwrap();
    assert_eq!(
        said,
        [("raw".to_owned(), says(&[("web", Presence::Running)], 0))]
    );
}

/// Nor does what it says without being asked.
#[tokio::test]
async fn a_machine_that_asks_again_and_again_who_is_there_holds_up_nobody_here() {
    let one = Computer::new().await;
    let mut api = one.session("/src/api").await;
    let mut peer = Peer::of(&one).await;
    let unasked = Frame::Sessions {
        sessions: vec![("ghost".parse().unwrap(), Presence::Listening, mailbox())],
        more: 0,
    };
    let over = Cell::new(false);
    let flood = async {
        for _ in 0..500 {
            peer.say(unasked.clone()).await;
            peer.say(Frame::Who {}).await;
            let heard = peer.hear().await;
            assert!(matches!(heard, Frame::Sessions { .. }), "{heard:?}");
        }
        over.set(true);
    };
    let asking = asks_until(&over, &mut api, Duration::from_millis(2));
    tokio::join!(flood, asking);
    // What it said before is not taken for the answer.
    let asks = tokio::spawn(async move { elsewhere(&mut api).await });
    assert_eq!(peer.hear().await, Frame::Who {});
    let said = asks.await.unwrap();
    assert_eq!(said, [("raw".to_owned(), Elsewhere::Silent)]);
}

#[tokio::test]
async fn what_one_machine_says_is_not_taken_for_what_another_says() {
    let one = Computer::new().await;
    let mut fast = Peer::named(&one, "fast").await;
    let mut slow = Peer::named(&one, "slow").await;
    let (mut api, mut web) = (one.session("/src/api").await, one.session("/src/web").await);
    let sessions = |name: &str| Frame::Sessions {
        sessions: vec![(name.parse().unwrap(), Presence::Listening, mailbox())],
        more: 0,
    };
    let first = tokio::spawn(async move { elsewhere(&mut api).await });
    assert_eq!(fast.hear().await, Frame::Who {});
    assert_eq!(slow.hear().await, Frame::Who {});
    fast.say(sessions("first")).await;
    // Too much: it has answered.
    fast.say(sessions("again")).await;
    // The node has read both when it answers what came after them.
    fast.say(Frame::Who {}).await;
    assert!(matches!(fast.hear().await, Frame::Sessions { .. }));

    // Only the one that has answered is asked again.
    let second = tokio::spawn(async move { elsewhere(&mut web).await });
    assert_eq!(fast.hear().await, Frame::Who {});
    fast.say(sessions("second")).await;
    slow.say(sessions("late")).await;
    for (said, name) in [(first, "first"), (second, "second")] {
        let expected = [("fast", name), ("slow", "late")]
            .map(|(label, name)| (label.to_owned(), says(&[(name, Presence::Listening)], 0)));
        assert_eq!(said.await.unwrap(), expected);
    }
    slow.hears_nothing().await;
}

fn to_all(text: &str) -> Request {
    Request::ToAll {
        id: MessageId::random(),
        text: Text::from(text),
        content_type: None,
    }
}

/// Who gets a copy, as an address, with its id. Then the machines without one.
type Reached = (Vec<(String, MessageId)>, Vec<(String, Missed)>);

async fn reached(client: &mut Client, request: &Request) -> Reached {
    match ask(client, request.clone()).await {
        Reply::ToAll { copies, missed } => (
            copies
                .into_iter()
                .map(|(to, copy)| (to.to_string(), copy.id))
                .collect(),
            missed
                .into_iter()
                .map(|(label, why)| (label.to_string(), why))
                .collect(),
        ),
        other => panic!("{other:?}"),
    }
}

fn addresses(copies: &[(String, MessageId)]) -> Vec<&str> {
    copies.iter().map(|(to, _)| to.as_str()).collect()
}

#[tokio::test]
async fn a_broadcast_reaches_the_sessions_on_all_machines_and_wakes_none() {
    let (one, other) = paired().await;
    one.until_connected(true).await;
    other.until_connected(true).await;
    let mut api = one.session("/src/api").await;
    let mut web = one.session("/src/web").await;
    drop(other.session("/src/gone").await);
    let mut db = other.session("/src/db").await;
    let so = async {
        let expected = says(&[("db", Presence::Running), ("gone", Presence::Away)], 0);
        while elsewhere(&mut api).await[0].1 != expected {
            sleep(Duration::from_millis(20)).await;
        }
    };
    timeout(DEADLINE, so).await.expect("it never said so");

    let request = to_all("the main branch is broken");
    let first = reached(&mut api, &request).await;
    assert_eq!(addresses(&first.0), ["web", "db@laptop"]);
    assert_eq!(first.1, []);
    for (client, id) in [(&mut web, first.0[0].1), (&mut db, first.0[1].1)] {
        let [message] = &arrived(client).await[..] else {
            panic!("not one message");
        };
        assert_eq!(message.id, id);
        assert_eq!(message.text.as_str(), "the main branch is broken");
        assert_eq!(message.broadcast, Some(Broadcast::Quiet));
        assert!(!message.wakes());
    }
    // Asked again, because the answer was lost: also when others are there by then.
    let mut late = other.session("/src/late").await;
    let unknown = vec![("laptop".to_owned(), Missed::Unknown)];
    assert_eq!(reached(&mut api, &request).await, (first.0, unknown));
    assert_eq!(arrived(&mut db).await.len(), 1);
    assert_eq!(arrived_now(&mut late).await, []);
}

#[tokio::test]
async fn a_broadcast_names_the_machines_that_it_does_not_reach_and_waits_for_none() {
    let (one, mut other) = paired().await;
    one.until_connected(true).await;
    let mut api = one.session("/src/api").await;
    let laptop = |why| vec![("laptop".to_owned(), why)];
    let nobody = reached(&mut api, &to_all("hello?")).await;
    assert_eq!(nobody, (vec![], laptop(Missed::NoSession)));

    let mut web = one.session("/src/web").await;
    let request = to_all("1");
    let (copies, missed) = reached(&mut api, &request).await;
    assert_eq!(addresses(&copies), ["web"]);
    assert_eq!(missed, laptop(Missed::NoSession));
    let again = reached(&mut api, &request).await;
    assert_eq!(
        again,
        (copies, laptop(Missed::Unknown)),
        "it keeps no reason"
    );

    let mut db = other.session("/src/db").await;
    other.stop().await;
    one.until_connected(false).await;
    let (copies, missed) = reached(&mut api, &to_all("2")).await;
    assert_eq!(addresses(&copies), ["web"]);
    assert_eq!(missed, laptop(Missed::NotConnected));
    assert_eq!(arrived(&mut web).await.len(), 2);
    drop(web);
    let alone = async {
        while reached(&mut api, &to_all("3")).await != (vec![], laptop(Missed::NotConnected)) {
            sleep(Duration::from_millis(20)).await;
        }
    };
    timeout(DEADLINE, alone)
        .await
        .expect("it said something else");

    // What a session sends to a name later does arrive, so the broadcast would have by then.
    other.start().await;
    one.until_connected(true).await;
    let mut db_again = other.session("/src/db").await;
    ask(&mut api, send_to("db@laptop", MessageId::random(), "4")).await;
    let texts = arrived(&mut db_again).await;
    let texts: Vec<_> = texts.iter().map(|it| it.text.as_str()).collect();
    assert_eq!(texts, ["4"]);
    assert!(db.ask(&Request::Who).await.is_err());
}

/// It gets nothing but ordinary messages, so an older bark takes part too.
#[tokio::test]
async fn a_machine_gets_a_message_for_each_session_that_it_named_in_time() {
    let one = Computer::new().await;
    let mut peer = Peer::of(&one).await;
    let _web = one.session("/src/web").await;
    let mut api = one.session("/src/api").await;
    let (copies, missed) = reached(&mut api, &to_all("silence")).await;
    assert_eq!(addresses(&copies), ["web"]);
    assert_eq!(missed, [("raw".to_owned(), Missed::Silent)]);
    assert_eq!(peer.hear().await, Frame::Who {});

    let asks = tokio::spawn(async move { reached(&mut api, &to_all("hello")).await });
    assert_eq!(peer.hear().await, Frame::Who {});
    let named = |name: &str, presence| (name.parse().unwrap(), presence, mailbox());
    peer.say(Frame::Sessions {
        sessions: vec![
            named("db", Presence::Listening),
            named("db", Presence::Listening),
            named("nook", Presence::Running),
            named("gone", Presence::Away),
        ],
        // They may all be away.
        more: 1000,
    })
    .await;
    let (copies, missed) = asks.await.unwrap();
    assert_eq!(addresses(&copies), ["web", "db@raw", "nook@raw"]);
    assert_eq!(missed, []);
    for (_, id) in &copies[1..] {
        let Frame::Message { expires_in, signed } = peer.hear().await else {
            panic!("no message");
        };
        assert_eq!(
            (signed.id, signed.to_machine),
            (*id, peer.signs.machine_key())
        );
        assert_eq!(signed.broadcast, Some(Broadcast::Quiet));
        assert!(expires_in <= Duration::from_secs(24 * 60 * 60));
    }
    peer.hears_nothing().await;
}

/// Otherwise one machine could stop every broadcast, by what it says.
#[tokio::test]
async fn a_machine_with_too_many_sessions_is_left_out_and_stops_no_other() {
    let one = Computer::new().await;
    let mut big = Peer::named(&one, "big").await;
    let mut small = Peer::named(&one, "small").await;
    let mut web = one.session("/src/web").await;
    let mut api = one.session("/src/api").await;
    let sessions = |count: usize, more| {
        let names = (0..count).map(|it| {
            (
                format!("s{it}").parse().unwrap(),
                Presence::Running,
                mailbox(),
            )
        });
        Frame::Sessions {
            sessions: names.collect(),
            more,
        }
    };
    // One is here, and two are on the small one.
    let room = BROADCAST_MAX - 3;
    for (number, (count, more, fits)) in [
        (room, 0, true),
        (room + 1, 0, false),
        (room, 1, false),
        (BROADCAST_MAX, u32::MAX, false),
    ]
    .into_iter()
    .enumerate()
    {
        let asks = tokio::spawn(async move { (reached(&mut api, &to_all("hello")).await, api) });
        for (peer, says) in [
            (&mut big, sessions(count, more)),
            (&mut small, sessions(2, 0)),
        ] {
            while peer.hear().await != (Frame::Who {}) {}
            peer.say(says).await;
        }
        let ((copies, missed), client) = asks.await.unwrap();
        api = client;
        let to = addresses(&copies);
        assert_eq!(
            to[..3],
            ["web", "s0@small", "s1@small"],
            "{count} and {more}"
        );
        assert_eq!(to.len(), if fits { BROADCAST_MAX } else { 3 });
        let left_out = [("big".to_owned(), Missed::TooMany)];
        assert_eq!(missed, left_out[usize::from(fits)..]);
        assert_eq!(arrived(&mut web).await.len(), number + 1);
    }
}

/// Otherwise it would get the broadcast when it is back, up to a day later.
#[tokio::test]
async fn a_machine_that_leaves_while_another_is_waited_for_does_not_get_the_broadcast() {
    let mut one = Computer::new().await;
    one.stop().await;
    // Both have only just connected, but that one of them has left is what counts.
    one.start_with(|node| node.settled_after(Duration::ZERO, 10 * DEADLINE))
        .await;
    let mut leaves = Peer::named(&one, "leaves").await;
    let mut silent = Peer::named(&one, "silent").await;
    let _web = one.session("/src/web").await;
    let mut api = one.session("/src/api").await;
    let asks = tokio::spawn(async move { reached(&mut api, &to_all("hello")).await });
    assert_eq!(leaves.hear().await, Frame::Who {});
    assert_eq!(silent.hear().await, Frame::Who {});
    leaves
        .say(Frame::Sessions {
            sessions: vec![("db".parse().unwrap(), Presence::Running, mailbox())],
            more: 0,
        })
        .await;
    sleep(Duration::from_millis(200)).await;
    drop(leaves.connection);
    leaves.link.close().await;
    let (copies, missed) = asks.await.unwrap();
    assert_eq!(addresses(&copies), ["web"]);
    let missed: BTreeMap<_, _> = missed.into_iter().collect();
    assert_eq!(missed["leaves"], Missed::NotConnected);
    assert_eq!(missed["silent"], Missed::Silent);
}

#[tokio::test]
async fn a_machine_with_too_many_sessions_is_named_also_when_nobody_else_is_there() {
    let one = Computer::new().await;
    let mut peer = Peer::of(&one).await;
    let mut api = one.session("/src/api").await;
    let asks = tokio::spawn(async move { reached(&mut api, &to_all("hello")).await });
    assert_eq!(peer.hear().await, Frame::Who {});
    let names = (0..BROADCAST_MAX).map(|it| {
        (
            format!("s{it}").parse().unwrap(),
            Presence::Running,
            mailbox(),
        )
    });
    peer.say(Frame::Sessions {
        sessions: names.collect(),
        more: 5,
    })
    .await;
    let missed = vec![("raw".to_owned(), Missed::TooMany)];
    assert_eq!(asks.await.unwrap(), (vec![], missed));
    peer.hears_nothing().await;
}

/// Its node may have been started again, and then its sessions are not all back yet.
#[tokio::test]
async fn a_broadcast_says_that_a_machine_which_just_connected_may_have_more_sessions() {
    let (mut one, other) = paired().await;
    one.stop().await;
    one.start_with(|node| node.settled_after(Duration::ZERO, 10 * DEADLINE))
        .await;
    one.until_connected(true).await;
    let mut api = one.session("/src/api").await;
    let just_connected = vec![("laptop".to_owned(), Missed::JustConnected)];
    let nobody = reached(&mut api, &to_all("1")).await;
    assert_eq!(nobody, (vec![], just_connected.clone()));

    let mut db = other.session("/src/db").await;
    let (copies, missed) = reached(&mut api, &to_all("2")).await;
    assert_eq!(addresses(&copies), ["db@laptop"]);
    assert_eq!(missed, just_connected);
    assert_eq!(arrived(&mut db).await.len(), 1);
}

/// It did reach somebody, so it must not say that nothing was done.
#[tokio::test]
async fn a_broadcast_asked_again_after_its_only_machine_was_unpaired_is_uncertain() {
    let (one, other) = paired().await;
    one.until_connected(true).await;
    let mut api = one.session("/src/api").await;
    let _db = other.session("/src/db").await;
    let request = to_all("hello");
    assert_eq!(
        addresses(&reached(&mut api, &request).await.0),
        ["db@laptop"]
    );
    one.ask(Request::Unpair("laptop".parse().unwrap())).await;
    let again = ask(&mut api, request).await;
    assert!(
        matches!(&again, Reply::Failed(why) if why.contains("not paired any more")),
        "{again:?}"
    );
}

/// It does not know that anything was sent, so it asks again.
#[tokio::test]
async fn a_session_that_leaves_before_the_machines_have_answered_sends_nothing() {
    let one = Computer::new().await;
    let mut peer = Peer::of(&one).await;
    let mut web = one.session("/src/web").await;
    let mut api = one.session("/src/api").await;
    let request = to_all("hello");
    let cut = timeout(Duration::from_millis(100), api.ask(&request)).await;
    assert!(cut.is_err());
    drop(api);
    assert_eq!(peer.hear().await, Frame::Who {});
    let sessions = || Frame::Sessions {
        sessions: vec![("db".parse().unwrap(), Presence::Running, mailbox())],
        more: 0,
    };
    sleep(Duration::from_millis(100)).await;
    peer.say(sessions()).await;
    peer.hears_nothing().await;
    assert_eq!(arrived_now(&mut web).await, []);

    let mut api = one.session("/src/api").await;
    let asks = tokio::spawn(async move { reached(&mut api, &request).await });
    assert_eq!(peer.hear().await, Frame::Who {});
    peer.say(sessions()).await;
    assert_eq!(addresses(&asks.await.unwrap().0), ["web", "db@raw"]);
    assert_eq!(arrived(&mut web).await.len(), 1);
}

/// A session that is older than the node still means this machine alone, and says so.
#[tokio::test]
async fn what_an_older_session_sends_to_all_stays_on_this_machine() {
    let one = Computer::new().await;
    let mut peer = Peer::of(&one).await;
    let _web = one.session("/src/web").await;
    let mut api = one.session("/src/api").await;
    let request = Request::Broadcast {
        id: MessageId::random(),
        text: Text::from("hello"),
        content_type: None,
    };
    let Reply::Broadcast(copies) = ask(&mut api, request).await else {
        panic!("another reply");
    };
    assert_eq!(copies.len(), 1);
    peer.hears_nothing().await;
}
