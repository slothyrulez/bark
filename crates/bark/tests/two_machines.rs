//! Two real nodes, paired, with a bad network between them.

mod place;
mod server;

use std::fs;
use std::path::Path;
use std::time::{Duration, Instant};

use bark_node::{
    Client, Folders, MessageId, Reply, Request, Sent, Text, link_secret, signing_key, store_key,
};
use bark_store::{Partner, Store};
use bark_testkit::network::Weather;
use bark_testkit::nodes::{Node, Two};
use bark_testkit::process::run;
use bark_testkit::wait::poll_until_for;
use place::BARK;
use serde_json::json;
use server::{Server, as_claude};

/// Long enough to notice that the other one is silent, and to try again after that.
const PATIENCE: Duration = Duration::from_secs(60);

fn folders(node: &Node) -> Folders {
    Folders {
        config: node.config.clone(),
        data: node.data.clone(),
        runtime: node.runtime.clone(),
    }
}

/// The keys that a node makes at its first start, made now.
fn keys(node: &Node) -> (Folders, Partner) {
    let folders = folders(node);
    folders.prepare().unwrap();
    store_key(&folders, None).unwrap();
    let machine = signing_key(&folders, None).unwrap().machine_key();
    let link = *link_secret(&folders, None, false).unwrap().key().as_bytes();
    let partner = Partner {
        machine,
        link,
        address: node.listen,
    };
    (folders, partner)
}

/// As `bark join` would leave them. It cannot pair them itself: each sees the other's packets
/// come from the network, not from the address that the other names.
async fn paired(two: &Two) {
    let (one, other) = (keys(&two.one), keys(&two.other));
    let sides = [
        (&one, &other, "other", two.reaches_other()),
        (&other, &one, "one", two.reaches_one()),
    ];
    for ((folders, own), (_, partner), label, at) in sides {
        let key = store_key(folders, None).unwrap();
        let mut store = Store::open(&folders.database(), &key).await.unwrap();
        let partner = Partner {
            address: at,
            ..partner.clone()
        };
        let label = label.parse().unwrap();
        store.pair(&own.machine, &label, &partner).await.unwrap();
        store.close().await.unwrap();
    }
}

/// What `bark peers` says of the other machine.
fn peer(node: &Node, label: &str) -> String {
    let said = run(&mut node.command(&["peers"]));
    let said = String::from_utf8(said.stdout).unwrap();
    let line = said
        .lines()
        .find(|line| line.starts_with(&format!("  {label}: ")));
    line.unwrap_or_default().to_owned()
}

/// No line gives a connection that took the place of another as the reason for none.
fn until(two: &Two, what: &str, is_connected: bool) {
    let state = match is_connected {
        true => ": connected,",
        // With a reason, if a dial has failed since.
        false => ": not connected",
    };
    poll_until_for(what, PATIENCE, || {
        let lines = [peer(&two.one, "other"), peer(&two.other, "one")];
        for line in &lines {
            assert!(!line.contains("took its place"), "{line}");
        }
        lines.iter().all(|line| line.contains(state))
    });
}

#[tokio::test]
async fn paired_nodes_find_each_other_again_after_silence_and_a_restart() {
    let mut two = Two::new(Path::new(BARK));
    paired(&two).await;
    two.start();
    until(&two, "they are connected", true);

    two.set(Weather::SILENT);
    until(&two, "both notice the silence", false);
    two.set(Weather::GOOD);
    until(&two, "they are connected again after the silence", true);

    two.one.kill();
    two.one.start();
    until(&two, "they are connected again after a restart", true);
}

/// As an agent sees it.
#[tokio::test]
async fn a_send_says_whether_the_other_machine_has_it() {
    let mut two = Two::new(Path::new(BARK));
    paired(&two).await;
    two.start();
    until(&two, "they are connected", true);
    let _api = session(&two.other, "/src/api").await;
    let mut command = two.one.command(&["mcp"]);
    as_claude(&mut command, "cli", "/src/web");
    let mut web = Server::session(command);
    let mut send = || web.works("send", json!({"to": "api@other", "text": "hello"}));
    let said = send();
    assert!(
        said.starts_with("api@other: delivered, maybe not seen yet, id "),
        "{said}"
    );
    two.other.kill();
    until_not_connected(&two);
    let said = send();
    let expected = "api@other: waits, because other is not connected now. bark sends it when other is back, id ";
    assert!(said.starts_with(expected), "{said}");
}

/// As the agents see it, from `send` to the answer.
#[tokio::test]
async fn files_go_from_a_session_to_one_on_the_other_machine() {
    let mut two = Two::new(Path::new(BARK));
    for node in [&two.one, &two.other] {
        // What this disk has left is not what is tested.
        let file = node.config.join("config.toml");
        let config = fs::read_to_string(&file).unwrap();
        fs::write(file, format!("{config}files_leave_free = 0\n")).unwrap();
    }
    paired(&two).await;
    two.start();
    until(&two, "they are connected", true);
    let root = tempfile::tempdir().unwrap();
    let root = root.path().canonicalize().unwrap();
    let open = |node: &Node, name: &str| {
        let folder = root.join(name);
        fs::create_dir_all(folder.join("docs")).unwrap();
        fs::write(folder.join("docs/form"), name).unwrap();
        let mut command = node.command(&["mcp"]);
        as_claude(&mut command, "cli", folder.to_str().unwrap());
        Server::session(command)
    };
    let (mut web, mut api) = (open(&two.one, "web"), open(&two.other, "api"));
    let order = json!({"to": "api@other", "text": "look", "files": ["docs"]});
    let said = web.works("send", order);
    assert!(said.starts_with("api@other: "), "{said}");

    let mut inbox = json!(null);
    poll_until_for("the message is there", PATIENCE, || {
        inbox = api.inbox();
        inbox["messages"][0].is_object()
    });
    let message = &inbox["messages"][0];
    assert_eq!(message["from"], "web@one");
    let file = &message["files"]["list"][0];
    assert_eq!(file["bytes"], 3);
    let path = Path::new(file["path"].as_str().unwrap());
    assert!(path.starts_with(two.other.data.canonicalize().unwrap()));
    assert!(path.ends_with("docs/form"), "{inbox}");
    assert_eq!(fs::read(path).unwrap(), b"web");
    let (who, _) = web.call("who", json!({}));
    let its = format!(
        "The id of your mailbox is {}.",
        message["from_id"].as_str().unwrap()
    );
    assert!(who.contains(&its), "{who}");

    let id = message["id"].as_str().unwrap();
    let said = api.works(
        "send",
        json!({"to": "web@one", "in_reply_to": id, "text": "thanks"}),
    );
    assert!(said.starts_with("web@one: delivered"), "{said}");
}

/// That `send` waits a moment for the other machine. The node does not wait with it.
#[tokio::test]
async fn others_are_served_while_a_send_waits_for_a_machine_that_says_nothing() {
    let mut two = Two::new(Path::new(BARK));
    paired(&two).await;
    two.start();
    until(&two, "they are connected", true);
    let mut api = session(&two.one, "/src/api").await;
    let _db = session(&two.one, "/src/db").await;
    let mut command = two.one.command(&["mcp"]);
    as_claude(&mut command, "cli", "/src/web");
    let mut web = Server::session(command);
    // Still connected, as far as the node knows.
    two.set(Weather::SILENT);
    // On a busy computer a node that does not wait may seem to, but not each time.
    let mut seen = Vec::new();
    for _ in 0..5 {
        let began = Instant::now();
        let slow = std::thread::spawn(move || {
            let said = web.works("send", json!({"to": "api@other", "text": "hello"}));
            (web, said, began.elapsed())
        });
        let mut longest = Duration::ZERO;
        while !slow.is_finished() {
            let asked = Instant::now();
            let sent = state(&mut api, &send_to("db", "hello")).await;
            assert_eq!(sent, Sent::Delivered);
            longest = longest.max(asked.elapsed());
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        let (back, said, whole) = slow.join().unwrap();
        web = back;
        assert!(said.starts_with("api@other: on its way"), "{said}");
        // If the node waited too, that would be at least half of it.
        if longest * 3 < whole {
            return;
        }
        seen.push((longest, whole));
    }
    panic!("another one waited this long, during a send that took so long: {seen:?}");
}

fn until_not_connected(two: &Two) {
    poll_until_for("it notices that the other one is gone", PATIENCE, || {
        peer(&two.one, "other").contains(": not connected")
    });
}

/// Once the node has started.
async fn client(node: &Node) -> Client {
    let until = Instant::now() + PATIENCE;
    loop {
        match Client::connect(&folders(node)).await {
            Ok(client) => return client,
            Err(error) => assert!(Instant::now() < until, "{error:?}"),
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// Where a session of that node starts.
async fn session(node: &Node, folder: &str) -> Client {
    let mut client = client(node).await;
    let request = Request::Enter {
        folder: folder.into(),
        before: None,
        conversation: None,
        window: None,
        agent: None,
        shares_parent: false,
        starters: None,
        is_certain: false,
    };
    let reply = client.ask(&request).await.unwrap();
    assert!(matches!(reply, Reply::Entered(_)), "{reply:?}");
    client
}

fn send_to(to: &str, text: &str) -> Request {
    Request::Send {
        to: vec![(to.parse().unwrap(), MessageId::random())],
        text: Text::from(text),
        content_type: None,
        in_reply_to: None,
        forward: None,
        no_hurry: false,
        quiet: Vec::new(),
    }
}

fn id(request: &Request) -> MessageId {
    match request {
        Request::Send { to, .. } => to[0].1,
        other => panic!("{other:?}"),
    }
}

/// The same request again only says how it stands.
async fn state(client: &mut Client, request: &Request) -> Sent {
    match client.ask(request).await.unwrap() {
        Reply::Sent { outcomes, .. } => outcomes[0].state,
        other => panic!("{other:?}"),
    }
}

async fn until_sent(client: &mut Client, requests: &[Request], expected: Sent) {
    let until = Instant::now() + PATIENCE;
    for request in requests {
        while state(client, request).await != expected {
            assert!(Instant::now() < until, "not {expected:?}: {request:?}");
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }
}

/// The texts that wait there, oldest first, once there are `many`.
async fn arrived(client: &mut Client, many: usize) -> Vec<(MessageId, String)> {
    let until = Instant::now() + PATIENCE;
    loop {
        let mut all = Vec::new();
        let mut after = 0;
        loop {
            let Reply::Inbox { page, .. } = client.ask(&Request::Inbox { after }).await.unwrap()
            else {
                panic!("no inbox");
            };
            let last = page.messages.last().map(|it| it.position);
            let texts = page.messages.into_iter().map(|it| it.message);
            all.extend(texts.map(|it| (it.id, it.text.as_str().to_owned())));
            match (page.more, last) {
                (0, _) | (_, None) => break,
                (_, Some(last)) => after = last,
            }
        }
        if all.len() >= many {
            return all;
        }
        assert!(Instant::now() < until, "only {} arrived", all.len());
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

async fn ack(client: &mut Client, ids: Vec<MessageId>) {
    let reply = client.ask(&Request::Ack(ids)).await.unwrap();
    assert!(matches!(reply, Reply::Acked(_)), "{reply:?}");
}

/// Lost, late and out of order, and both machines stop while messages are on their way: each one
/// arrives once and in order, and its end comes back. Some go again over a new connection.
#[tokio::test]
async fn messages_cross_a_bad_network_and_stops_once_and_in_order() {
    let mut two = Two::new(Path::new(BARK));
    paired(&two).await;
    two.start();
    until(&two, "they are connected", true);
    let (mut api, mut web) = (
        session(&two.one, "/src/api").await,
        session(&two.other, "/src/web").await,
    );
    two.set(Weather {
        lost: 0.2,
        late: Duration::from_millis(5),
        mixed: Duration::from_millis(20),
        ..Weather::GOOD
    });
    let texts: Vec<_> = (0..30).map(|number| number.to_string()).collect();
    let requests: Vec<_> = texts
        .iter()
        .map(|text| send_to("web@other", text))
        .collect();
    for request in &requests {
        state(&mut api, request).await;
    }
    // Entered again before its node noticed that it left, it would get another name.
    drop(api);
    arrived(&mut web, 3).await;
    two.one.kill();
    two.one.start();
    arrived(&mut web, 10).await;
    drop(web);
    two.other.kill();
    two.other.start();
    let (mut api, mut web) = (
        session(&two.one, "/src/api").await,
        session(&two.other, "/src/web").await,
    );
    let arrived = arrived(&mut web, texts.len()).await;
    let shown: Vec<_> = arrived.iter().map(|(_, text)| text.clone()).collect();
    assert_eq!(shown, texts);
    ack(&mut web, arrived.into_iter().map(|(id, _)| id).collect()).await;
    until_sent(&mut api, &requests, Sent::Acked).await;
}

/// D1 and D2: the sender stops after the other one took the message, before it heard so.
#[tokio::test]
async fn a_sender_that_stopped_before_it_heard_accepted_sends_again_and_it_arrives_once() {
    let mut two = Two::new(Path::new(BARK));
    paired(&two).await;
    two.start();
    until(&two, "they are connected", true);
    let mut web = session(&two.other, "/src/web").await;
    let request = send_to("web@other", "once");
    {
        let mut api = session(&two.one, "/src/api").await;
        two.network.to_one.set(Weather::SILENT);
        assert_eq!(state(&mut api, &request).await, Sent::Queued);
        arrived(&mut web, 1).await;
        assert_eq!(
            state(&mut api, &request).await,
            Sent::Queued,
            "it heard nothing"
        );
    }
    two.one.kill();
    two.one.start();
    // D1: it kept the message, before anybody asks about it. It still hears nothing.
    let log = Request::Log {
        id: Some(id(&request)),
        at_most: 1,
    };
    match client(&two.one).await.ask(&log).await.unwrap() {
        Reply::Log(tracks) => {
            let steps: Vec<_> = tracks[0].steps.iter().map(|(_, step)| *step).collect();
            assert_eq!(steps, [bark_node::Step::Queued], "{tracks:?}");
        }
        other => panic!("{other:?}"),
    }
    two.set(Weather::GOOD);
    until(&two, "they are connected again", true);
    let mut api = session(&two.one, "/src/api").await;
    until_sent(&mut api, std::slice::from_ref(&request), Sent::Delivered).await;
    let arrived = arrived(&mut web, 1).await;
    assert_eq!(arrived.len(), 1, "{arrived:?}");
    ack(&mut web, vec![arrived[0].0]).await;
    until_sent(&mut api, &[request], Sent::Acked).await;
}

/// The receiver stops after the message was acknowledged there, before the sender heard so.
#[tokio::test]
async fn a_receiver_that_stopped_before_its_receipt_was_heard_sends_it_again() {
    let mut two = Two::new(Path::new(BARK));
    paired(&two).await;
    two.start();
    until(&two, "they are connected", true);
    let mut api = session(&two.one, "/src/api").await;
    let request = send_to("web@other", "acknowledged");
    {
        let mut web = session(&two.other, "/src/web").await;
        state(&mut api, &request).await;
        let arrived = arrived(&mut web, 1).await;
        until_sent(&mut api, std::slice::from_ref(&request), Sent::Delivered).await;
        two.network.to_one.set(Weather::SILENT);
        ack(&mut web, vec![arrived[0].0]).await;
    }
    two.other.kill();
    assert_eq!(
        state(&mut api, &request).await,
        Sent::Delivered,
        "it heard nothing"
    );
    two.set(Weather::GOOD);
    two.other.start();
    until_sent(&mut api, &[request], Sent::Acked).await;
}

/// D12: the receipt waits on the other machine until this one has it, and counts once.
#[tokio::test]
async fn a_sender_that_stopped_before_it_heard_the_receipt_hears_it_later_and_once() {
    let mut two = Two::new(Path::new(BARK));
    paired(&two).await;
    two.start();
    until(&two, "they are connected", true);
    let mut web = session(&two.other, "/src/web").await;
    let request = send_to("web@other", "acknowledged");
    {
        let mut api = session(&two.one, "/src/api").await;
        state(&mut api, &request).await;
        let arrived = arrived(&mut web, 1).await;
        until_sent(&mut api, std::slice::from_ref(&request), Sent::Delivered).await;
        two.network.to_one.set(Weather::SILENT);
        ack(&mut web, vec![arrived[0].0]).await;
        assert_eq!(
            state(&mut api, &request).await,
            Sent::Delivered,
            "it heard nothing"
        );
    }
    two.one.kill();
    two.one.start();
    two.set(Weather::GOOD);
    let mut api = session(&two.one, "/src/api").await;
    until_sent(&mut api, std::slice::from_ref(&request), Sent::Acked).await;
    let log = Request::Log {
        id: Some(id(&request)),
        at_most: 1,
    };
    match client(&two.one).await.ask(&log).await.unwrap() {
        Reply::Log(tracks) => {
            let acked = tracks[0].steps.iter();
            let acked = acked.filter(|(_, step)| *step == bark_node::Step::Acked);
            assert_eq!(acked.count(), 1, "{tracks:?}");
        }
        other => panic!("{other:?}"),
    }
}
