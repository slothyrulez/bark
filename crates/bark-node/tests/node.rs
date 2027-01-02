//! The node and its clients, inside the test's own process. What needs real processes is tested
//! with the program itself.

use std::fs::{self, Permissions};
use std::io::{self, BufRead as _, BufReader, Write as _};
use std::net::Shutdown;
use std::os::fd::OwnedFd;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime};

use bark_node::{
    ACKED_MAX, Acked, BROADCAST_MAX, Broadcast, Client, ClientError, Folders, Holder, Load, Node,
    NodeError, Notices, Outcome, Page, Presence, Process, Reason, Renamed, Reply, Request, Sent,
    SessionAddress, Starters, Unread, Unwoken, Waiting, admit, store_key,
};
use bark_proto::{MailboxId, MessageId, Refusal, SessionName, Text};
use bark_store::{Comer, Store};
use bark_testkit::clock::movable;
use bark_testkit::process::LIMIT;
use bark_testkit::syncs::count;
use bark_testkit::wait::{DEADLINE, poll_for, poll_until};
use tempfile::TempDir;
use tokio::io::{AsyncBufReadExt as _, AsyncReadExt, AsyncWriteExt};
use tokio::net::UnixStream;
use tokio::runtime::Builder;
use tokio::sync::oneshot;
use tokio::time::timeout;

/// Runs on a thread of its own, until it is stopped or dropped.
struct Running {
    folders: Folders,
    stop: Option<oneshot::Sender<()>>,
    thread: Option<JoinHandle<()>>,
}

fn folders(root: &TempDir) -> Folders {
    Folders {
        config: root.path().join("config"),
        data: root.path().join("data"),
        runtime: root.path().join("run"),
    }
}

/// Everybody who may come back to it is there already.
fn start(folders: &Folders) -> Running {
    start_with(folders, |node| {
        node.settled_after(Duration::ZERO, Duration::ZERO)
    })
}

fn start_with(folders: &Folders, change: impl FnOnce(Node) -> Node + Send + 'static) -> Running {
    let (stop, stopped) = oneshot::channel();
    let (ready, is_ready) = std::sync::mpsc::channel();
    let its = folders.clone();
    let thread = std::thread::spawn(move || {
        let runtime = Builder::new_current_thread().enable_all().build().unwrap();
        runtime.block_on(async {
            let node = change(Node::start(&its, None).await.unwrap());
            ready.send(()).unwrap();
            node.run(async { drop(stopped.await) }).await;
        });
    });
    is_ready
        .recv_timeout(LIMIT)
        .expect("the node did not start");
    Running {
        folders: folders.clone(),
        stop: Some(stop),
        thread: Some(thread),
    }
}

impl Running {
    async fn client(&self) -> Client {
        Client::connect(&self.folders).await.unwrap()
    }

    async fn session(&self, folder: &str) -> (Client, SessionName) {
        let mut client = self.client().await;
        let name = enter(&mut client, folder, None).await;
        (client, name)
    }

    fn stop(mut self) {
        self.end();
    }

    fn end(&mut self) {
        drop(self.stop.take());
        if let Some(thread) = self.thread.take() {
            let ended = thread.join();
            assert!(ended.is_ok() || std::thread::panicking(), "it panicked");
        }
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        self.end();
    }
}

async fn enter(client: &mut Client, folder: &str, before: Option<&SessionName>) -> SessionName {
    let request = Request::Enter {
        folder: folder.into(),
        before: before.cloned(),
        conversation: None,
        window: None,
        agent: None,
        shares_parent: false,
        starters: None,
        is_certain: false,
    };
    match client.ask(&request).await.unwrap() {
        Reply::Entered(name) => name,
        other => panic!("{other:?}"),
    }
}

struct Answer {
    id: MessageId,
    state: Sent,
    reason: Option<Reason>,
    answered: Option<Acked>,
    too_deep: bool,
}

async fn send(client: &mut Client, to: &str, text: &str, answers: Option<MessageId>) -> Answer {
    let id = MessageId::random();
    let request = Request::Send {
        to: vec![(to.parse().unwrap(), id)],
        text: Text::from(text),
        content_type: None,
        in_reply_to: answers,
        forward: None,
        no_hurry: false,
        quiet: Vec::new(),
    };
    match client.ask(&request).await.unwrap() {
        Reply::Sent {
            outcomes,
            answered,
            too_deep,
            ..
        } => Answer {
            id,
            too_deep,
            state: outcomes[0].state,
            reason: outcomes[0].reason,
            answered,
        },
        other => panic!("{other:?}"),
    }
}

async fn inbox(client: &mut Client) -> Vec<Waiting> {
    list(client, 0).await.0.messages
}

async fn list(client: &mut Client, after: i64) -> (Page, Notices) {
    match client.ask(&Request::Inbox { after }).await.unwrap() {
        Reply::Inbox { page, notices, .. } => (page, notices),
        other => panic!("{other:?}"),
    }
}

async fn ack(client: &mut Client, waiting: &Waiting) -> Acked {
    end(client, waiting.message.id).await
}

async fn end(client: &mut Client, id: MessageId) -> Acked {
    match client.ask(&Request::Ack(vec![id])).await.unwrap() {
        Reply::Acked(acked) => acked[0],
        other => panic!("{other:?}"),
    }
}

fn texts(waiting: &[Waiting]) -> Vec<&str> {
    let texts = waiting.iter().map(|waiting| waiting.message.text.as_str());
    texts.collect()
}

#[tokio::test]
async fn two_sessions_exchange_messages() {
    let root = tempfile::tempdir().unwrap();
    let node = start(&folders(&root));
    let (mut api, _) = node.session("/src/api").await;
    let (mut web, _) = node.session("/src/web").await;

    let sent = send(&mut api, "web", "is the form ready?", None).await;
    assert_eq!(
        (sent.state, sent.reason, sent.answered),
        (Sent::Delivered, None, None)
    );
    let waiting = inbox(&mut web).await;
    assert_eq!(texts(&waiting), ["is the form ready?"]);
    let message = &waiting[0].message;
    assert_eq!(message.id, sent.id);
    assert_eq!(message.from.as_str(), "api", "the node fills this in");
    assert!(message.clone().verify().is_ok());

    let reply = send(&mut web, "api", "yes", Some(sent.id)).await;
    assert_eq!(reply.answered, Some(Acked::Now));
    assert!(inbox(&mut web).await.is_empty());
    let waiting = inbox(&mut api).await;
    assert_eq!(texts(&waiting), ["yes"]);
    assert_eq!(waiting[0].message.in_reply_to, Some(sent.id));
    assert_eq!(ack(&mut api, &waiting[0]).await, Acked::Now);
    assert_eq!(ack(&mut api, &waiting[0]).await, Acked::Before);
    assert!(inbox(&mut api).await.is_empty());
}

#[tokio::test]
async fn the_answer_says_what_became_of_a_message() {
    let root = tempfile::tempdir().unwrap();
    let folders = folders(&root);
    folders.prepare().unwrap();
    let config = "mailbox_max_messages = 1\nmessage_max_bytes = 5\n";
    fs::write(folders.config.join("config.toml"), config).unwrap();
    let node = start(&folders);
    let (mut api, _) = node.session("/src/api").await;
    let (mut web, _) = node.session("/src/web").await;

    assert_eq!(
        send(&mut api, "web", "1", None).await.state,
        Sent::Delivered
    );
    let full = send(&mut api, "web", "2", None).await;
    let why = Some(Refusal::MailboxFull.into());
    assert_eq!((full.state, full.reason), (Sent::Queued, why));
    // It arrives as soon as there is room.
    let waiting = inbox(&mut web).await;
    assert_eq!(texts(&waiting), ["1"]);
    ack(&mut web, &waiting[0]).await;
    assert_eq!(texts(&inbox(&mut web).await), ["2"]);
}

#[tokio::test]
async fn a_connection_speaks_only_for_its_own_mailbox() {
    let root = tempfile::tempdir().unwrap();
    let node = start(&folders(&root));
    let mut client = node.client().await;
    for request in [
        Request::Inbox { after: 0 },
        Request::Send {
            to: vec![("api".parse().unwrap(), MessageId::random())],
            text: Text::from("hello"),
            content_type: None,
            in_reply_to: None,
            forward: None,
            no_hurry: false,
            quiet: Vec::new(),
        },
    ] {
        let reply = client.ask(&request).await.unwrap();
        assert!(matches!(reply, Reply::Failed(_)), "{reply:?}");
    }
    assert_eq!(enter(&mut client, "/src/web", None).await.as_str(), "web");
    let again = Request::Enter {
        folder: "/src/api".into(),
        before: None,
        conversation: None,
        window: None,
        agent: None,
        shares_parent: false,
        starters: None,
        is_certain: false,
    };
    let reply = client.ask(&again).await.unwrap();
    assert!(matches!(reply, Reply::Failed(_)), "{reply:?}");

    let (mut api, _) = node.session("/src/api").await;
    send(&mut api, "web", "for web", None).await;
    let (mut other, name) = node.session("/src/web").await;
    assert_eq!(name.as_str(), "web-2");
    assert!(inbox(&mut other).await.is_empty());
    let waiting = inbox(&mut client).await;
    assert_eq!(ack(&mut other, &waiting[0]).await, Acked::Unknown);
    assert_eq!(texts(&inbox(&mut client).await), ["for web"]);
}

#[tokio::test]
async fn a_mailbox_is_free_again_when_its_connection_closes() {
    let root = tempfile::tempdir().unwrap();
    let node = start(&folders(&root));
    let (web, _) = node.session("/src/web").await;
    let (mut api, _) = node.session("/src/api").await;
    drop(web);
    // It is told about the end of a connection, and may hear of the next one first.
    let until = Instant::now() + LIMIT;
    loop {
        assert!(Instant::now() < until, "the mailbox is not free again");
        let (mut next, name) = node.session("/src/web").await;
        if name.as_str() == "web" {
            send(&mut api, "web", "hello", None).await;
            assert_eq!(texts(&inbox(&mut next).await), ["hello"]);
            break;
        }
    }
}

#[tokio::test]
async fn messages_and_mailboxes_outlive_the_node() {
    let root = tempfile::tempdir().unwrap();
    let folders = folders(&root);
    let node = start(&folders);
    let (mut api, _) = node.session("/src/api").await;
    let (_first, _) = node.session("/src/web").await;
    let (_second, second) = node.session("/src/web").await;
    send(&mut api, second.as_str(), "hello", None).await;
    node.stop();
    assert!(!folders.socket().exists());
    assert!(matches!(
        api.ask(&Request::Inbox { after: 0 }).await,
        Err(ClientError::Lost(_))
    ));
    assert!(matches!(
        Client::connect(&folders).await,
        Err(ClientError::NotRunning)
    ));

    let node = start(&folders);
    let mut web = node.client().await;
    assert_eq!(enter(&mut web, "/src/web", Some(&second)).await, second);
    let waiting = inbox(&mut web).await;
    assert_eq!(texts(&waiting), ["hello"]);
    assert!(
        waiting[0].message.clone().verify().is_ok(),
        "the key is the same"
    );
}

/// The first one has the lock, and goes on as if nothing had happened.
#[tokio::test]
async fn a_second_node_stops_and_touches_nothing() {
    let root = tempfile::tempdir().unwrap();
    let first = folders(&root);
    let node = start(&first);
    let (mut api, _) = node.session("/src/api").await;
    let socket = fs::metadata(first.socket()).unwrap().ino();

    let other = |name: &str| root.path().join(name);
    let mut same_data = first.clone();
    same_data.runtime = other("run-2");
    let mut same_runtime = first.clone();
    (same_runtime.data, same_runtime.config) = (other("data-2"), other("config-2"));
    for second in [&first, &same_data, &same_runtime] {
        let error = Node::start(second, None).await.err().expect("it started");
        assert!(matches!(error, NodeError::Running(_)), "{error}");
        assert!(error.to_string().contains("another node"), "{error}");
    }
    assert!(!other("data-2").join("bark.db").exists());
    assert_eq!(fs::metadata(first.socket()).unwrap().ino(), socket);
    assert!(inbox(&mut api).await.is_empty());
    node.client().await;
}

#[tokio::test]
async fn the_socket_is_private() {
    let root = tempfile::tempdir().unwrap();
    let folders = folders(&root);
    let _node = start(&folders);
    let mode = |path: &Path| fs::metadata(path).unwrap().mode() & 0o777;
    assert_eq!(mode(&folders.socket()), 0o600);
    assert_eq!(mode(&folders.runtime), 0o700);
    assert_eq!(mode(&folders.data.join("bark.lock")), 0o600);
}

/// A test cannot become another user, so this checks the decision and not the connection.
#[test]
fn only_the_same_user_is_let_in() {
    assert!(admit(Ok(1000), 1000).is_ok());
    for other in [Ok(0), Ok(1001), Err(io::Error::other("unknown"))] {
        assert!(admit(other, 1000).is_err());
    }
    assert!(admit(Ok(1000), 0).is_err(), "nor does root let others in");
}

#[tokio::test]
async fn a_folder_that_others_can_write_to_stops_the_node() {
    let root = tempfile::tempdir().unwrap();
    let folders = folders(&root);
    folders.prepare().unwrap();
    fs::set_permissions(&folders.runtime, Permissions::from_mode(0o777)).unwrap();
    let error = Node::start(&folders, None).await.err().unwrap();
    assert!(matches!(error, NodeError::Folder(_)), "{error}");
}

#[tokio::test]
async fn half_a_request_is_not_carried_out() {
    let root = tempfile::tempdir().unwrap();
    let node = start(&folders(&root));
    let (mut web, _) = node.session("/src/web").await;
    let mut raw = UnixStream::connect(node.folders.socket()).await.unwrap();
    raw.write_all(b"{\"enter\":{\"folder\":{\"Unix\":[47,97]},\"before\":null}}\n")
        .await
        .unwrap();
    let mut entered = [0; 64];
    let length = raw.read(&mut entered).await.unwrap();
    assert_eq!(&entered[..length], b"{\"entered\":\"a\"}\n");
    // Whole, but for the end of the line.
    raw.write_all(
        b"{\"send\":{\"to\":\"web\",\"text\":\"x\",\"content_type\":null,\"in_reply_to\":null}}",
    )
    .await
    .unwrap();
    drop(raw);
    // When nobody is in the mailbox, the node has seen the end.
    until(&mut web, "a", Presence::Away).await;
    assert!(inbox(&mut web).await.is_empty());
}

/// Otherwise its mailbox would be free for others, and it could not tell what had happened.
#[tokio::test]
async fn a_request_that_is_too_long_is_refused_and_the_session_goes_on() {
    let root = tempfile::tempdir().unwrap();
    let node = start(&folders(&root));
    let (mut api, _) = node.session("/src/api").await;
    for length in [300 * 1024, 3 * 1024 * 1024, 20 * 1024 * 1024] {
        let request = Request::Send {
            to: vec![("api".parse().unwrap(), MessageId::random())],
            text: Text::from("x".repeat(length)),
            content_type: None,
            in_reply_to: None,
            forward: None,
            no_hurry: false,
            quiet: Vec::new(),
        };
        let reply = api.ask(&request).await.unwrap();
        assert!(
            matches!(&reply, Reply::Rejected(why) if why.contains("long") || why.contains("at most")),
            "{reply:?}"
        );
    }
    assert!(inbox(&mut api).await.is_empty());
    assert_eq!(
        node.session("/src/api").await.1.as_str(),
        "api-2",
        "it still has its own"
    );
}

/// The reply that nobody waited for would otherwise be taken for the reply to the next request.
#[tokio::test]
async fn a_client_whose_request_was_cut_short_is_of_no_use_any_more() {
    let root = tempfile::tempdir().unwrap();
    let node = start(&folders(&root));
    let (mut api, _) = node.session("/src/api").await;
    let asked = std::future::poll_fn(|context| {
        let request = Request::Inbox { after: 0 };
        let mut ask = std::pin::pin!(api.ask(&request));
        assert!(ask.as_mut().poll(context).is_pending());
        std::task::Poll::Ready(())
    });
    asked.await;
    let error = api.ask(&Request::Inbox { after: 0 }).await.unwrap_err();
    assert!(matches!(error, ClientError::Lost(_)), "{error}");
}

#[tokio::test]
async fn what_the_node_does_not_know_is_an_answer_that_quotes_nothing() {
    let root = tempfile::tempdir().unwrap();
    let node = start(&folders(&root));
    let mut raw = UnixStream::connect(node.folders.socket()).await.unwrap();
    raw.write_all(b"{\"secret\":1}\n\"who\"\n").await.unwrap();
    raw.shutdown().await.unwrap();
    let mut said = String::new();
    raw.read_to_string(&mut said).await.unwrap();
    assert_eq!(said.lines().count(), 2, "{said}");
    assert!(
        said.contains("version") && said.contains("enter a mailbox first"),
        "{said}"
    );
    assert!(!said.contains("secret"), "{said}");
}

/// Neither the bytes nor what they are part of comes back, and the session goes on.
#[tokio::test]
async fn a_request_that_is_not_utf_8_is_refused_and_the_session_goes_on() {
    let root = tempfile::tempdir().unwrap();
    let node = start(&folders(&root));
    let mut raw = UnixStream::connect(node.folders.socket()).await.unwrap();
    let mut asks = b"{\"enter\":{\"folder\":{\"Unix\":[47,97]},\"before\":null}}\n".to_vec();
    let id = MessageId::random();
    asks.extend(format!("{{\"send\":{{\"to\":[[\"a\",\"{id}\"]],\"text\":\"zebra ").bytes());
    asks.extend(b"\xff\xfe\",\"content_type\":null,\"in_reply_to\":null}}\n\"who\"\n");
    raw.write_all(&asks).await.unwrap();
    raw.shutdown().await.unwrap();
    let mut said = String::new();
    raw.read_to_string(&mut said).await.unwrap();
    let lines: Vec<_> = said.lines().collect();
    assert_eq!(lines.len(), 3, "{said}");
    assert_eq!(lines[0], "{\"entered\":\"a\"}");
    assert!(lines[1].starts_with("{\"failed\":"), "{said}");
    assert!(lines[2].contains("\"a\""), "it is still `a`: {said}");
    assert!(!said.contains("zebra"), "{said}");
    let (mut a, _) = node.session("/a").await;
    assert_eq!(texts(&inbox(&mut a).await), [""; 0]);
}

/// Its answers fill the socket's buffer. The node must not wait for it.
#[tokio::test]
async fn a_client_that_never_reads_blocks_nobody() {
    let root = tempfile::tempdir().unwrap();
    let node = start(&folders(&root));
    let (mut api, _) = node.session("/src/api").await;
    let (mut web, _) = node.session("/src/web").await;
    let big = "x".repeat(200 * 1024);
    for _ in 0..4 {
        assert_eq!(
            send(&mut api, "web", &big, None).await.state,
            Sent::Delivered
        );
    }
    let mut silent = UnixStream::connect(node.folders.socket()).await.unwrap();
    let enter = b"{\"enter\":{\"folder\":{\"Unix\":[47,119]},\"before\":null}}\n";
    silent.write_all(enter).await.unwrap();
    let mut entered = [0; 64];
    let length = silent.read(&mut entered).await.unwrap();
    assert_eq!(&entered[..length], b"{\"entered\":\"w\"}\n");
    for _ in 0..4 {
        assert_eq!(send(&mut api, "w", &big, None).await.state, Sent::Delivered);
    }
    for _ in 0..4 {
        let ask = b"{\"inbox\":{\"after\":0}}\n";
        silent.write_all(ask).await.unwrap();
    }
    silent.readable().await.unwrap();
    assert_eq!(list(&mut web, 0).await.0.more, 3);
    // Nor does it keep the node from stopping.
    node.stop();
}

#[tokio::test]
async fn a_folder_whose_name_is_not_unicode_has_a_mailbox_too() {
    use std::os::unix::ffi::OsStringExt;
    let root = tempfile::tempdir().unwrap();
    let node = start(&folders(&root));
    let mut client = node.client().await;
    let folder = std::ffi::OsString::from_vec(b"/src/caf\xe9".to_vec());
    let request = Request::Enter {
        folder,
        before: None,
        conversation: None,
        window: None,
        agent: None,
        shares_parent: false,
        starters: None,
        is_certain: false,
    };
    let reply = client.ask(&request).await.unwrap();
    assert_eq!(reply, Reply::Entered("caf".parse().unwrap()));
}

#[tokio::test]
async fn a_program_that_cannot_run_is_an_error_at_once() {
    let root = tempfile::tempdir().unwrap();
    let folders = folders(&root);
    let error = Client::connect_or_start(&folders, Path::new("/no/such/bark"), DEADLINE).await;
    let error = error.unwrap_err();
    assert!(matches!(error, ClientError::Broken(_)), "{error}");
    assert!(error.to_string().contains("/no/such/bark"), "{error}");
    poll_until("nothing was made", || !folders.runtime.exists());
}

/// A client that lost the answer asks again, and cannot know how far the node came.
#[tokio::test]
async fn a_request_to_send_that_comes_twice_sends_once() {
    let root = tempfile::tempdir().unwrap();
    let folders = folders(&root);
    let mut node = start(&folders);
    let (mut api, _) = node.session("/src/api").await;
    let (mut web, _) = node.session("/src/web").await;
    let _db = node.session("/src/db").await;
    let question = send(&mut web, "api", "which form?", None).await.id;
    inbox(&mut api).await;
    let to = ["web", "db"].map(|name| (name.parse().unwrap(), MessageId::random()));
    let request = Request::Send {
        to: to.to_vec(),
        text: Text::from("the first"),
        content_type: None,
        in_reply_to: Some(question),
        forward: None,
        no_hurry: false,
        quiet: Vec::new(),
    };
    for expected in [Acked::Now, Acked::Before] {
        match api.ask(&request).await.unwrap() {
            Reply::Sent {
                outcomes, answered, ..
            } => {
                assert_eq!(answered, Some(expected));
                assert_eq!(outcomes.len(), 2);
                for (outcome, (_, id)) in outcomes.iter().zip(&to) {
                    assert_eq!((outcome.id, outcome.state), (*id, Sent::Delivered));
                }
            }
            other => panic!("{other:?}"),
        }
        node.stop();
        // What was sent stays sent, although it would be refused now.
        fs::write(
            folders.config.join("config.toml"),
            "message_max_bytes = 5\n",
        )
        .unwrap();
        node = start(&folders);
        api = node.session("/src/api").await.0;
    }
    let (mut web, _) = node.session("/src/web").await;
    assert_eq!(texts(&inbox(&mut web).await), ["the first"]);
}

#[tokio::test]
async fn a_wrong_list_reaches_nobody() {
    let root = tempfile::tempdir().unwrap();
    let node = start(&folders(&root));
    let (mut api, _) = node.session("/src/api").await;
    let (mut web, _) = node.session("/src/web").await;
    let (mut db, _) = node.session("/src/db").await;
    let ask = async |api: &mut Client, to: Vec<(SessionName, MessageId)>| {
        let here = |(session, id)| {
            (
                SessionAddress {
                    session,
                    machine: None,
                },
                id,
            )
        };
        let request = Request::Send {
            to: to.into_iter().map(here).collect(),
            text: Text::from("hello"),
            content_type: None,
            in_reply_to: None,
            forward: None,
            no_hurry: false,
            quiet: Vec::new(),
        };
        api.ask(&request).await.unwrap()
    };
    let name = |name: &str| name.parse::<SessionName>().unwrap();
    let to = [name("web"), name("db")].map(|name| (name, MessageId::random()));
    let same = [(to[0].0.clone(), to[0].1), (to[1].0.clone(), to[0].1)];
    let many = (0..101).map(|_| (name("web"), MessageId::random()));
    let unknown = [(name("nobody"), to[0].1), to[0].clone()];
    for wrong in [vec![], same.to_vec(), unknown.to_vec(), many.collect()] {
        let reply = ask(&mut api, wrong).await;
        let refused = matches!(reply, Reply::Failed(_) | Reply::Rejected(_));
        assert!(refused, "{reply:?}");
        assert!(inbox(&mut web).await.is_empty());
    }
    ask(&mut api, to.to_vec()).await;
    for client in [&mut web, &mut db] {
        assert_eq!(texts(&inbox(client).await), ["hello"]);
    }
}

#[tokio::test]
async fn a_long_mailbox_comes_in_parts() {
    let root = tempfile::tempdir().unwrap();
    let node = start(&folders(&root));
    let (mut api, _) = node.session("/src/api").await;
    for number in 0..25 {
        send(&mut api, "api", &number.to_string(), None).await;
    }
    let first = list(&mut api, 0).await.0;
    assert_eq!((first.messages.len(), first.more), (20, 5));
    let rest = list(&mut api, first.messages[19].position).await.0;
    assert_eq!(texts(&rest.messages), ["20", "21", "22", "23", "24"]);
    assert_eq!(rest.more, 0);

    let long = "x".repeat(20_000);
    for _ in 0..2 {
        send(&mut api, "api", &long, None).await;
    }
    let last = rest.messages[4].position;
    assert_eq!(list(&mut api, last).await.0.messages.len(), 1);
}

/// Changes what is stored, as only somebody with the key of the database can.
async fn tamper(folders: &Folders, sql: &str) {
    let key = fs::read(folders.config.join("store.key")).unwrap();
    let options = turso::EncryptionOpts {
        cipher: "aes256gcm".into(),
        hexkey: key.iter().map(|byte| format!("{byte:02x}")).collect(),
    };
    let path = folders.data.join("bark.db");
    let builder = turso::Builder::new_local(path.to_str().unwrap())
        .experimental_encryption(true)
        .with_encryption(options);
    let connection = builder.build().await.unwrap().connect().unwrap();
    assert_eq!(connection.execute(sql, ()).await.unwrap(), 1);
}

#[tokio::test]
async fn a_message_that_was_changed_is_never_shown_and_its_sender_is_told() {
    let another = MessageId::random();
    for change in [
        "replace(message, 'pay ten', 'pay all')".to_owned(),
        // Otherwise the node would look for that one for ever.
        format!("replace(message, id, '{another}')"),
        // A real one of the same session, which would then arrive twice.
        "(SELECT message FROM outbox WHERE message LIKE '%later%')".to_owned(),
    ] {
        a_changed_message_is_refused(&change).await;
    }
}

async fn a_changed_message_is_refused(change: &str) {
    let root = tempfile::tempdir().unwrap();
    let folders = folders(&root);
    folders.prepare().unwrap();
    let config = folders.config.join("config.toml");
    fs::write(&config, "mailbox_max_messages = 1\n").unwrap();
    let node = start(&folders);
    let (mut api, _) = node.session("/src/api").await;
    let (web, _) = node.session("/src/web").await;
    send(&mut api, "web", "the first", None).await;
    let changed = send(&mut api, "web", "pay ten", None).await;
    assert_eq!(changed.state, Sent::Queued);
    send(&mut api, "web", "later", None).await;
    drop((api, web));
    node.stop();
    let sql = format!("UPDATE outbox SET message = {change} WHERE message LIKE '%pay ten%'");
    tamper(&folders, &sql).await;

    let node = start(&folders);
    let (mut api, _) = node.session("/src/api").await;
    let (mut web, _) = node.session("/src/web").await;
    // It delivers what waited right after its start, but it may answer before that.
    let end = std::time::Instant::now() + DEADLINE;
    let notices = loop {
        let notices = list(&mut api, 0).await.1.notices;
        if !notices.is_empty() || std::time::Instant::now() >= end {
            break notices;
        }
    };
    assert_eq!(notices.len(), 1);
    assert_eq!(
        (notices[0].id, notices[0].reason),
        (changed.id, Some(Refusal::BadSignature.into()))
    );
    let first = inbox(&mut web).await;
    assert_eq!(texts(&first), ["the first"]);
    assert_eq!(ack(&mut web, &first[0]).await, Acked::Now);
    assert_eq!(texts(&inbox(&mut web).await), ["later"]);
}

/// It waits for room in a full mailbox, and meanwhile the user lowers the limit.
#[tokio::test]
async fn an_acknowledgement_ends_messages_and_notices_that_were_listed() {
    let root = tempfile::tempdir().unwrap();
    let folders = folders(&root);
    folders.prepare().unwrap();
    let config = folders.config.join("config.toml");
    fs::write(&config, "mailbox_max_messages = 1\n").unwrap();
    let node = start(&folders);
    let (mut api, _) = node.session("/src/api").await;
    let (web, _) = node.session("/src/web").await;
    let first = send(&mut api, "web", "1", None).await.id;
    let refused = send(&mut api, "web", "123456", None).await;
    assert_eq!(refused.state, Sent::Queued);
    let refused = refused.id;
    drop((api, web));
    node.stop();
    fs::write(&config, "message_max_bytes = 5\n").unwrap();
    let node = start(&folders);
    let (mut api, _) = node.session("/src/api").await;
    let (mut web, _) = node.session("/src/web").await;
    let hello = send(&mut web, "api", "hello", None).await.id;

    assert_eq!(end(&mut web, first).await, Acked::Unknown, "not listed");
    list(&mut web, 0).await;
    assert_eq!(end(&mut web, first).await, Acked::Now);
    assert_eq!(end(&mut api, refused).await, Acked::Unknown, "not shown");
    let (page, notices) = list(&mut api, 0).await;
    let notice = &notices.notices[0];
    assert_eq!(
        (notice.id, notice.reason),
        (refused, Some(Refusal::TooLarge.into()))
    );
    let after = page.messages[0].position;
    assert_eq!(list(&mut api, after).await.1, Notices::default());
    let request = Request::Ack(vec![hello, MessageId::random(), refused]);
    for ended in [Acked::Now, Acked::Before] {
        let reply = api.ask(&request).await.unwrap();
        assert_eq!(reply, Reply::Acked(vec![ended, Acked::Unknown, ended]));
    }
    assert_eq!(
        list(&mut api, 0).await,
        (Page::default(), Notices::default())
    );
}

/// Each one takes the node a while, and everybody else waits for that.
#[tokio::test]
async fn an_acknowledgement_of_too_many_ends_nothing() {
    let root = tempfile::tempdir().unwrap();
    let node = start(&folders(&root));
    let (mut api, _) = node.session("/src/api").await;
    let id = send(&mut api, "api", "hello", None).await.id;
    inbox(&mut api).await;
    let mut ids: Vec<_> = (0..ACKED_MAX).map(|_| MessageId::random()).collect();
    ids.push(id);
    match api.ask(&Request::Ack(ids.clone())).await.unwrap() {
        Reply::Rejected(why) => assert!(why.contains("at most 1000"), "{why}"),
        other => panic!("{other:?}"),
    }
    assert_eq!(inbox(&mut api).await.len(), 1);
    ids.remove(0);
    match api.ask(&Request::Ack(ids)).await.unwrap() {
        Reply::Acked(all) => {
            assert_eq!(all.len(), ACKED_MAX);
            assert_eq!(all.last(), Some(&Acked::Now));
        }
        other => panic!("{other:?}"),
    }
    assert!(inbox(&mut api).await.is_empty());
}

/// The agent would be told that its answer failed, and the question would be gone.
#[tokio::test]
async fn an_answer_that_cannot_be_sent_ends_nothing() {
    let root = tempfile::tempdir().unwrap();
    let folders = folders(&root);
    folders.prepare().unwrap();
    fs::write(
        folders.config.join("config.toml"),
        "message_max_bytes = 5\n",
    )
    .unwrap();
    let node = start(&folders);
    let (mut api, _) = node.session("/src/api").await;
    let (mut web, _) = node.session("/src/web").await;
    let question = send(&mut api, "web", "which", None).await.id;
    let answer = |to: &str, text: &str, answers| Request::Send {
        to: vec![(to.parse().unwrap(), MessageId::random())],
        text: Text::from(text),
        content_type: None,
        in_reply_to: Some(answers),
        forward: None,
        no_hurry: false,
        quiet: Vec::new(),
    };
    let not_listed = web.ask(&answer("api", "this", question)).await.unwrap();
    assert!(matches!(not_listed, Reply::Rejected(_)), "{not_listed:?}");
    inbox(&mut web).await;
    for (request, why) in [
        (answer("nobody", "this", question), "nobody"),
        (answer("api", "123456", question), "6 bytes"),
        (answer("api", "this", MessageId::random()), "not listed"),
    ] {
        match web.ask(&request).await.unwrap() {
            Reply::Rejected(reason) => assert!(reason.contains(why), "{reason}"),
            other => panic!("{other:?}"),
        }
        assert_eq!(inbox(&mut web).await.len(), 1, "{why}");
        assert!(inbox(&mut api).await.is_empty(), "{why}");
    }
}

/// Its old name leads nowhere any more, but the answer does.
#[tokio::test]
async fn an_answer_finds_who_asked_under_an_old_name() {
    let (ahead, clock) = movable();
    let root = tempfile::tempdir().unwrap();
    let node = start_with(&folders(&root), |node| {
        node.settled_after(Duration::ZERO, Duration::ZERO)
            .clock(clock)
    });
    let (mut api, _) = node.session("/src/api").await;
    let (mut web, _) = node.session("/src/web").await;
    let mut questions = Vec::new();
    for text in ["which", "when"] {
        questions.push(send(&mut api, "web", text, None).await.id);
    }
    assert_eq!(inbox(&mut web).await.len(), 2);
    let renamed = api.ask(&Request::Rename("back".parse().unwrap())).await;
    assert!(
        matches!(renamed, Ok(Reply::Renamed(Renamed::Done))),
        "{renamed:?}"
    );
    ahead.store(8 * 24 * 60 * 60, Ordering::Relaxed);

    let why = rejected(&mut web, &to_several(&["api"], None)).await;
    assert!(why.contains("no session has the name api"), "{why}");
    let answer = send(&mut web, "api", "this", Some(questions[0])).await;
    assert_eq!(
        (answer.state, answer.answered),
        (Sent::Delivered, Some(Acked::Now))
    );
    assert_eq!(inbox(&mut api).await.len(), 1);

    // Both names are its own, so it gets one copy.
    let both = to_several(&["api", "back"], Some(questions[1]));
    let sent = web.ask(&both).await.unwrap();
    assert!(matches!(sent, Reply::Sent { .. }), "{sent:?}");
    assert_eq!(inbox(&mut api).await.len(), 2);
}

/// Also when it is asked again, because the client did not hear the answer: nobody gets a second copy.
#[tokio::test]
async fn a_wrong_name_in_a_list_does_not_stop_the_others() {
    let root = tempfile::tempdir().unwrap();
    let node = start(&folders(&root));
    let (mut api, _) = node.session("/src/api").await;
    let (mut web, _) = node.session("/src/web").await;
    let nowhere = (Sent::Refused, Some(Refusal::UnknownRecipient.into()));
    let request = to_several(&["webb", "web", "web@nowhere"], None);
    for _ in 0..2 {
        match api.ask(&request).await.unwrap() {
            Reply::Sent { outcomes, .. } => {
                let of = |it: &Outcome| (it.state, it.reason);
                let states: Vec<_> = outcomes.iter().map(of).collect();
                assert_eq!(states, [nowhere, (Sent::Delivered, None), nowhere]);
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(texts(&inbox(&mut web).await), ["hello"]);
    }
    // The answer has said it already.
    assert_eq!(list_notices(&mut api).await, Notices::default());
    // An answer ends the question, so it still goes to all or to nobody.
    let question = send(&mut web, "api", "which", None).await.id;
    inbox(&mut api).await;
    let reply = api.ask(&to_several(&["web", "webb"], Some(question))).await;
    match reply.unwrap() {
        Reply::Rejected(why) => assert!(why.contains("webb"), "{why}"),
        other => panic!("{other:?}"),
    }
    assert_eq!(inbox(&mut api).await.len(), 1);
    assert_eq!(inbox(&mut web).await.len(), 1);
}

/// Otherwise the agent would hear that nobody got it, and send it again.
#[tokio::test]
async fn a_repeated_list_says_what_became_of_it_although_a_name_leads_elsewhere_now() {
    let root = tempfile::tempdir().unwrap();
    let node = start(&folders(&root));
    let (mut api, _) = node.session("/src/api").await;
    let (mut web, _) = node.session("/src/web").await;
    // Both names lead to it.
    let site = Request::Rename("site".parse().unwrap());
    web.ask(&site).await.unwrap();
    let to = ["front", "site", "web"].map(|name| (name.parse().unwrap(), MessageId::random()));
    let request = Request::Send {
        to: to.to_vec(),
        text: Text::from("hello"),
        content_type: None,
        in_reply_to: None,
        forward: None,
        no_hurry: false,
        quiet: Vec::new(),
    };
    let first = api.ask(&request).await.unwrap();
    match &first {
        Reply::Sent { outcomes, .. } => {
            let states: Vec<_> = outcomes.iter().map(|it| it.state).collect();
            assert_eq!(states, [Sent::Refused, Sent::Delivered, Sent::Delivered]);
        }
        other => panic!("{other:?}"),
    }
    let front = Request::Rename("front".parse().unwrap());
    web.ask(&front).await.unwrap();
    assert_eq!(api.ask(&request).await.unwrap(), first);
    assert_eq!(texts(&inbox(&mut web).await), ["hello"]);
}

#[tokio::test]
async fn an_id_that_another_session_used_is_refused_with_that_reason() {
    let root = tempfile::tempdir().unwrap();
    let node = start(&folders(&root));
    let (mut api, _) = node.session("/src/api").await;
    let (mut db, _) = node.session("/src/db").await;
    let (mut web, _) = node.session("/src/web").await;
    let used = send(&mut api, "web", "one", None).await.id;
    let request = Request::Send {
        to: vec![("web".parse().unwrap(), used)],
        text: Text::from("two"),
        content_type: None,
        in_reply_to: None,
        forward: None,
        no_hurry: false,
        quiet: Vec::new(),
    };
    match db.ask(&request).await.unwrap() {
        Reply::Rejected(why) => assert!(why.contains("id was used"), "{why}"),
        other => panic!("{other:?}"),
    }
    assert_eq!(texts(&inbox(&mut web).await), ["one"]);
}

async fn list_notices(client: &mut Client) -> Notices {
    list(client, 0).await.1
}

#[tokio::test]
async fn two_names_of_one_mailbox_get_one_copy() {
    let root = tempfile::tempdir().unwrap();
    let node = start(&folders(&root));
    let (mut api, _) = node.session("/src/api").await;
    let (mut web, _) = node.session("/src/web").await;
    let front = Request::Rename("front".parse().unwrap());
    web.ask(&front).await.unwrap();
    let to = ["web", "front"].map(|name| (name.parse().unwrap(), MessageId::random()));
    let request = Request::Send {
        to: to.to_vec(),
        text: Text::from("hello"),
        content_type: None,
        in_reply_to: None,
        forward: None,
        no_hurry: false,
        quiet: Vec::new(),
    };
    for _ in 0..2 {
        match api.ask(&request).await.unwrap() {
            Reply::Sent { outcomes, .. } => {
                let copy = |outcome: &Outcome| (outcome.id, outcome.state);
                let copies: Vec<_> = outcomes.iter().map(copy).collect();
                assert_eq!(copies, [(to[0].1, Sent::Delivered); 2]);
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(texts(&inbox(&mut web).await), ["hello"]);
    }
}

/// `web` has to act, and so it is woken, also where it is named a second time among those that are only told.
#[tokio::test]
async fn a_copy_wakes_nobody_and_the_message_beside_it_does() {
    let root = tempfile::tempdir().unwrap();
    let node = start(&folders(&root));
    let (mut api, _) = node.session("/src/api").await;
    let (mut web, _) = node.session("/src/web").await;
    let (mut db, _) = node.session("/src/db").await;
    let front = Request::Rename("front".parse().unwrap());
    web.ask(&front).await.unwrap();
    let to = ["web", "db", "front"].map(|name| (name.parse().unwrap(), MessageId::random()));
    let request = Request::Send {
        to: to.to_vec(),
        text: Text::from("merged"),
        content_type: None,
        in_reply_to: None,
        forward: None,
        no_hurry: false,
        quiet: vec![to[1].1, to[2].1],
    };
    // Asked again, it changes nothing.
    for _ in 0..2 {
        let Reply::Sent { outcomes, .. } = api.ask(&request).await.unwrap() else {
            panic!("not sent");
        };
        let ids: Vec<_> = outcomes.iter().map(|it| it.id).collect();
        assert_eq!(ids, [to[0].1, to[1].1, to[0].1]);
    }
    for (client, is_quiet) in [(&mut web, false), (&mut db, true)] {
        let got = inbox(client).await;
        assert_eq!(texts(&got), ["merged"]);
        assert_eq!(got[0].message.no_hurry, is_quiet);
        assert_eq!(got[0].message.broadcast, None);
    }
}

#[tokio::test]
async fn a_renamed_session_goes_on_with_its_new_name() {
    let root = tempfile::tempdir().unwrap();
    let node = start(&folders(&root));
    let (mut api, _) = node.session("/src/api").await;
    let (mut web, _) = node.session("/src/web").await;
    let name = |name: &str| name.parse::<SessionName>().unwrap();
    let rename = async |web: &mut Client, to| web.ask(&Request::Rename(name(to))).await.unwrap();
    assert_eq!(
        rename(&mut web, "api").await,
        Reply::Renamed(Renamed::Taken)
    );
    for _ in 0..2 {
        let reply = rename(&mut web, "front").await;
        assert_eq!(reply, Reply::Renamed(Renamed::Done));
    }
    for to in ["web", "front"] {
        assert_eq!(send(&mut api, to, to, None).await.state, Sent::Delivered);
    }
    assert_eq!(texts(&inbox(&mut web).await), ["web", "front"]);
    send(&mut web, "api", "hello", None).await;
    assert_eq!(inbox(&mut api).await[0].message.from, name("front"));
    drop(web);
    // The mailbox is free under its new name as soon as the node hears that the session is gone.
    let until = std::time::Instant::now() + DEADLINE;
    loop {
        let who = api.ask(&Request::Who).await.unwrap();
        let others = |presence| vec![(name("front"), presence)];
        let expected = |presence| Reply::Who {
            name: name("api"),
            others: others(presence),
        };
        if who == expected(Presence::Away) {
            break;
        }
        assert_eq!(who, expected(Presence::Running));
        assert!(std::time::Instant::now() < until);
    }
}

/// The process that started this one stands for Claude Code. It started every client here, so the
/// last one that enters is its session.
fn session() -> i32 {
    std::os::unix::process::parent_id().cast_signed()
}

fn mail(from: &[(&str, usize)]) -> Reply {
    let one = |(name, number): &(&str, usize)| (name.parse().unwrap(), *number);
    Reply::Unread(Unread {
        from: from.iter().map(one).collect(),
        ..Unread::default()
    })
}

/// What a hook hears that is woken.
async fn in_time<T>(heard: impl Future<Output = T>) -> T {
    let heard = timeout(LIMIT, heard).await;
    heard.expect("the hook is not woken")
}

/// What the hook hears that must hear something. However busy the computer is, it comes.
async fn told(hook: &mut Client) -> Reply {
    let request = Request::Wait {
        session: session(),
        conversation: None,
        says_heard: false,
    };
    in_time(hook.ask(&request)).await.unwrap()
}

/// What the hook hears, or `None` if it hears nothing, also after the pause that a session gets
/// between two times that it is woken.
async fn soon(hook: &mut Client) -> Option<Reply> {
    let request = Request::Wait {
        session: session(),
        conversation: None,
        says_heard: false,
    };
    let asked = tokio::time::timeout(Duration::from_millis(3500), hook.ask(&request));
    asked.await.ok().map(Result::unwrap)
}

async fn presence(client: &mut Client, of: &str) -> Presence {
    match client.ask(&Request::Who).await.unwrap() {
        Reply::Who { others, .. } => {
            let mut others = others.into_iter();
            others.find(|(name, _)| name.as_str() == of).unwrap().1
        }
        other => panic!("{other:?}"),
    }
}

async fn until(client: &mut Client, of: &str, expected: Presence) {
    let end = std::time::Instant::now() + DEADLINE;
    while presence(client, of).await != expected {
        assert!(std::time::Instant::now() < end, "never {expected:?}");
    }
}

#[tokio::test]
async fn d09_a_message_wakes_its_session_once() {
    let root = tempfile::tempdir().unwrap();
    let node = start(&folders(&root));
    let (mut api, _) = node.session("/src/api").await;
    let (mut db, _) = node.session("/src/db").await;
    let (mut web, _) = node.session("/src/web").await;
    let mut hook = node.client().await;
    let request = Request::Wait {
        session: session(),
        conversation: None,
        says_heard: false,
    };
    let (heard, ()) = tokio::join!(in_time(hook.ask(&request)), async {
        until(&mut api, "web", Presence::Listening).await;
        send(&mut api, "db", "not for web", None).await;
        send(&mut api, "web", "1", None).await;
    });
    assert_eq!(heard.unwrap(), mail(&[("api", 1)]));
    assert_eq!(presence(&mut api, "web").await, Presence::Running);
    // While no hook waits, several may come.
    for text in ["2", "3"] {
        send(&mut api, "web", text, None).await;
    }
    send(&mut db, "web", "4", None).await;
    let mut hook = node.client().await;
    assert_eq!(told(&mut hook).await, mail(&[("api", 2), ("db", 1)]));
    assert_eq!(soon(&mut node.client().await).await, None, "again");
    // D8: a session that slept through all of that still has them.
    assert_eq!(at_prompt(&node).await, mail(&[("api", 3), ("db", 1)]));
    assert_eq!(inbox(&mut web).await.len(), 4);
    assert_eq!(at_prompt(&node).await, listed_before(4));
    assert_eq!(soon(&mut hook).await, None, "it is only a reminder");
}

/// What the hook hears at a prompt of the newest session of this process.
async fn at_prompt(node: &Running) -> Reply {
    asks_at_prompt(node, None).await
}

/// What it hears at a prompt of the one that has this conversation.
async fn at_prompt_of(node: &Running, conversation: &str) -> Reply {
    asks_at_prompt(node, Some(conversation)).await
}

async fn asks_at_prompt(node: &Running, conversation: Option<&str>) -> Reply {
    let unread = Request::Unread {
        session: session(),
        conversation: conversation.map(Into::into),
    };
    node.client().await.ask(&unread).await.unwrap()
}

/// How many were listed before, with nothing else to say.
fn listed_before(listed: usize) -> Reply {
    Reply::Unread(Unread {
        listed,
        ..Unread::default()
    })
}

/// Which of the listed ones this conversation has had in full before.
async fn given(client: &mut Client) -> Vec<bool> {
    inbox(client).await.iter().map(|it| it.given).collect()
}

async fn in_full(client: &mut Client, id: MessageId) -> Reply {
    client.ask(&Request::InFull(id)).await.unwrap()
}

/// Another conversation has none of the texts, nor has another session of the same process.
#[tokio::test]
async fn each_conversation_is_given_a_message_in_full_once() {
    let root = tempfile::tempdir().unwrap();
    let node = start(&folders(&root));
    let (mut api, _) = node.session("/src/api").await;
    let mut web = node.client().await;
    assert_eq!(resume(&mut web, "/src/web", "1").await.to_string(), "web");
    send(&mut api, "web", "1", None).await;
    assert_eq!(given(&mut web).await, [false]);
    send(&mut api, "web", "2", None).await;
    assert_eq!(given(&mut web).await, [true, false]);
    assert_eq!(given(&mut web).await, [true, true]);

    let mut db = node.client().await;
    assert_eq!(resume(&mut db, "/src/db", "2").await.to_string(), "db");
    send(&mut api, "db", "3", None).await;
    assert_eq!(given(&mut db).await, [false]);
    assert_eq!(given(&mut web).await, [true, true]);

    // The server of the session was started again, and so may its conversation have been.
    drop(web);
    let mut web = node.client().await;
    resume(&mut web, "/src/web", "1").await;
    assert_eq!(given(&mut web).await, [false, false]);
}

/// After `/clear` the agent has none of what it listed before. Back in the first conversation it has.
#[tokio::test]
async fn a_new_conversation_of_the_same_session_is_given_all_in_full() {
    let root = tempfile::tempdir().unwrap();
    let node = start(&folders(&root));
    let (mut api, _) = node.session("/src/api").await;
    let mut web = node.client().await;
    resume(&mut web, "/src/web", "1").await;
    send(&mut api, "web", "1", None).await;
    for (conversation, before) in [
        ("1", false),
        ("1", true),
        ("2", false),
        ("2", true),
        ("1", true),
    ] {
        at_prompt_in(&node, conversation).await;
        assert_eq!(given(&mut web).await, [before], "{conversation}");
    }
}

/// What is on another page still waits, so it is not forgotten.
#[tokio::test]
async fn a_list_of_several_pages_is_given_in_full_once() {
    let root = tempfile::tempdir().unwrap();
    let node = start(&folders(&root));
    let (mut api, _) = node.session("/src/api").await;
    let (mut web, _) = node.session("/src/web").await;
    for number in 0..25 {
        send(&mut api, "web", &number.to_string(), None).await;
    }
    for before in [false, true, true] {
        let (first, _) = list(&mut web, 0).await;
        assert_eq!((first.messages.len(), first.more), (20, 5));
        let (second, _) = list(&mut web, first.messages[19].position).await;
        assert_eq!((second.messages.len(), second.more), (5, 0));
        let all = first.messages.iter().chain(&second.messages);
        assert!(
            all.map(|it| it.given).all(|given| given == before),
            "{before}"
        );
    }
}

/// It is asked for because its text is not there any more, or because only this one is wanted.
#[tokio::test]
async fn one_message_comes_in_full_by_its_id_and_counts_as_given_then() {
    let root = tempfile::tempdir().unwrap();
    let node = start(&folders(&root));
    let (mut api, _) = node.session("/src/api").await;
    let (mut db, _) = node.session("/src/db").await;
    let (mut web, _) = node.session("/src/web").await;
    for text in ["1", "2"] {
        send(&mut api, "web", text, None).await;
    }
    let listed = inbox(&mut web).await;
    let ids: Vec<_> = listed.iter().map(|it| it.message.id).collect();
    for _ in 0..2 {
        let Reply::Inbox { page, notices, .. } = in_full(&mut web, ids[1]).await else {
            panic!("no message");
        };
        assert_eq!((page.messages.len(), page.more), (1, 0));
        let it = &page.messages[0];
        assert_eq!((it.message.id, it.given, it.seen), (ids[1], false, true));
        assert_eq!(notices.notices, []);
    }
    assert_eq!(given(&mut web).await, [true, true]);

    let refused = async |client: &mut Client, id| match in_full(client, id).await {
        Reply::Rejected(why) => why,
        other => panic!("{other:?}"),
    };
    let unknown = refused(&mut db, ids[1]).await;
    assert_eq!(
        unknown,
        format!("no message {} is in your mailbox", ids[1]),
        "of another mailbox"
    );
    let none = MessageId::random();
    assert_eq!(
        refused(&mut web, none).await,
        format!("no message {none} is in your mailbox")
    );
    assert_eq!(end(&mut web, ids[1]).await, Acked::Now);
    assert!(refused(&mut web, ids[1]).await.contains("has ended"));
    assert_eq!(given(&mut web).await, [true]);
}

/// Its session has not acknowledged it, and no reminder has counted it.
#[tokio::test]
async fn a_message_that_was_first_shown_by_its_id_is_in_the_next_reminder() {
    let root = tempfile::tempdir().unwrap();
    let node = start(&folders(&root));
    let (mut api, _) = node.session("/src/api").await;
    let (mut web, _) = node.session("/src/web").await;
    send(&mut api, "web", "1", None).await;
    inbox(&mut web).await;
    for listed in [1, 0] {
        assert_eq!(at_prompt(&node).await, listed_before(listed));
    }
    let second = send(&mut api, "web", "2", None).await.id;
    in_full(&mut web, second).await;
    for listed in [2, 0] {
        assert_eq!(at_prompt(&node).await, listed_before(listed));
    }
    in_full(&mut web, second).await;
    assert_eq!(
        at_prompt(&node).await,
        listed_before(0),
        "it was shown before"
    );
}

/// The one that was fetched is no news any more, and the other one still is.
#[tokio::test]
async fn a_message_that_was_not_listed_yet_comes_by_its_id_and_leaves_the_others_unread() {
    let root = tempfile::tempdir().unwrap();
    let node = start(&folders(&root));
    let (mut api, _) = node.session("/src/api").await;
    let (mut web, _) = node.session("/src/web").await;
    let first = send(&mut api, "web", "1", None).await.id;
    send(&mut api, "web", "2", None).await;
    let Reply::Inbox { page, .. } = in_full(&mut web, first).await else {
        panic!("no message");
    };
    assert!(!page.messages[0].seen && !page.messages[0].given);
    let Reply::Unread(unread) = at_prompt(&node).await else {
        panic!("no news");
    };
    assert_eq!((unread.from.len(), unread.listed), (1, 1));
    assert_eq!(given(&mut web).await, [true, false]);
}

/// Unread mail is told at every prompt. What the agent has listed is only a reminder: said at every prompt, it teaches
/// agents to skip what bark says. If a hook is cut off before it says it, the agent hears of it ten minutes later.
#[tokio::test]
async fn mail_that_was_listed_before_is_mentioned_every_ten_minutes() {
    let root = tempfile::tempdir().unwrap();
    let (node, later) = start_later(&folders(&root));
    let after = |minutes: u64| later.store(minutes * 60, Ordering::Relaxed);
    let (mut api, _) = node.session("/src/api").await;
    let (mut web, _) = node.session("/src/web").await;
    send(&mut api, "web", "1", None).await;
    for _ in 0..3 {
        assert_eq!(at_prompt(&node).await, mail(&[("api", 1)]));
    }
    let first = inbox(&mut web).await;
    let expected = [1, 0, 0];
    for listed in expected {
        assert_eq!(at_prompt(&node).await, listed_before(listed));
    }
    after(9);
    assert_eq!(at_prompt(&node).await, listed_before(0));
    after(10);
    for listed in expected {
        assert_eq!(at_prompt(&node).await, listed_before(listed));
    }

    // With unread mail the line is there anyway, and says all of it.
    send(&mut api, "web", "2", None).await;
    let both = Reply::Unread(Unread {
        from: vec![("api".into(), 1)],
        listed: 1,
        ..Unread::default()
    });
    for _ in 0..3 {
        assert_eq!(at_prompt(&node).await, both);
    }
    // Whether the agent has seen this list, the node does not know.
    assert_eq!(inbox(&mut web).await.len(), 2);
    for listed in [2, 0, 0] {
        assert_eq!(at_prompt(&node).await, listed_before(listed));
    }
    // An empty part of the list shows nothing again.
    assert!(list(&mut web, i64::MAX).await.0.messages.is_empty());
    assert_eq!(at_prompt(&node).await, listed_before(0));
    ack(&mut web, &first[0]).await;
    after(20);
    assert_eq!(at_prompt(&node).await, listed_before(1));
}

/// An agent knows nothing of what one before it has listed.
#[tokio::test]
async fn whoever_does_not_know_what_was_listed_hears_of_it_at_once() {
    let root = tempfile::tempdir().unwrap();
    let node = start(&folders(&root));
    let (mut api, _) = node.session("/src/api").await;
    let mut web = node.client().await;
    assert_eq!(resume(&mut web, "/src/web", "1").await.as_str(), "web");
    send(&mut api, "web", "for the first", None).await;
    has_now(&node, "1").await;
    let once = async |listed| {
        assert_eq!(at_prompt(&node).await, listed_before(listed));
        assert_eq!(at_prompt(&node).await, listed_before(0));
    };
    assert_eq!(inbox(&mut web).await.len(), 1);
    once(1).await;
    // The hook of each prompt says the conversation again.
    has_now(&node, "1").await;
    assert_eq!(at_prompt(&node).await, listed_before(0));
    has_now(&node, "cleared").await;
    once(1).await;

    // Another session of the folder takes the name over, and with it the mail.
    let mut new = node.client().await;
    assert_eq!(resume(&mut new, "/src/web", "2").await.as_str(), "web-2");
    send(&mut api, "web-2", "for the second", None).await;
    assert_eq!(inbox(&mut new).await.len(), 1);
    once(1).await;
    drop(web);
    until(&mut api, "web", Presence::Away).await;
    let takes = Request::Rename("web".parse().unwrap());
    let taken = new.ask(&takes).await.unwrap();
    assert_eq!(taken, Reply::Renamed(Renamed::Done));
    once(2).await;

    // The same mailbox for whoever comes next.
    drop(new);
    until(&mut api, "web", Presence::Away).await;
    let mut again = node.client().await;
    assert_eq!(resume(&mut again, "/src/web", "2").await.as_str(), "web");
    once(2).await;
}

#[tokio::test]
async fn a_hook_that_comes_before_its_server_is_told_as_soon_as_that_is_there() {
    let root = tempfile::tempdir().unwrap();
    let folders = folders(&root);
    let node = start(&folders);
    let (web, _) = node.session("/src/web").await;
    let (mut api, _) = node.session("/src/api").await;
    drop(web);
    send(&mut api, "web", "hello", None).await;
    drop(api);
    node.stop();

    let node = start(&folders);
    let mut hook = node.client().await;
    let request = Request::Wait {
        session: session(),
        conversation: None,
        says_heard: false,
    };
    let mut heard = std::pin::pin!(hook.ask(&request));
    let early = tokio::time::timeout(Duration::from_millis(100), &mut heard).await;
    assert!(early.is_err(), "{early:?}");
    assert_eq!(at_prompt(&node).await, mail(&[]), "it has no mailbox yet");
    let _web = node.session("/src/web").await;
    assert_eq!(in_time(heard).await.unwrap(), mail(&[("api", 1)]));
}

/// It ends a moment before the message comes, when the node cannot know yet, or before it has read the
/// answer.
#[tokio::test]
#[cfg_attr(
    target_os = "macos",
    ignore = "a Mac tells the node neither, so hooks say what they heard"
)]
async fn d21_what_a_hook_did_not_hear_goes_to_the_next_one() {
    for ends_before in [true, false] {
        let root = tempfile::tempdir().unwrap();
        let node = start(&folders(&root));
        let (mut api, _) = node.session("/src/api").await;
        let _web = node.session("/src/web").await;
        let mut hook = UnixStream::connect(node.folders.socket()).await.unwrap();
        let mut request = serde_json::to_vec(&Request::Wait {
            session: session(),
            conversation: None,
            says_heard: false,
        })
        .unwrap();
        request.push(b'\n');
        hook.write_all(&request).await.unwrap();
        until(&mut api, "web", Presence::Listening).await;
        let _open = if ends_before {
            let hook = hook.into_std().unwrap();
            // To the node it still seems to wait.
            hook.shutdown(Shutdown::Read).unwrap();
            send(&mut api, "web", "hello", None).await;
            Some(hook)
        } else {
            send(&mut api, "web", "hello", None).await;
            in_time(hook.readable()).await.unwrap();
            drop(hook);
            None
        };
        let heard = told(&mut node.client().await).await;
        assert_eq!(heard, mail(&[("api", 1)]), "{ends_before}");
        assert_eq!(soon(&mut node.client().await).await, None, "again");
    }
}

/// The answer was read, but nobody can say by whom: the hook was killed before it could wake anybody.
#[tokio::test]
async fn d21_a_hook_that_says_what_it_heard_has_not_heard_before_that() {
    let root = tempfile::tempdir().unwrap();
    let node = start(&folders(&root));
    let (mut api, _) = node.session("/src/api").await;
    let _web = node.session("/src/web").await;
    send(&mut api, "web", "hello", None).await;
    let wait = Request::Wait {
        session: session(),
        conversation: None,
        says_heard: true,
    };
    let expected = mail(&[("api", 1)]);
    for says_it in [false, false, true] {
        let mut hook = node.client().await;
        let heard = in_time(hook.ask(&wait)).await.unwrap();
        assert_eq!(heard, expected);
        if says_it {
            assert_eq!(hook.ask(&Request::Heard).await.unwrap(), Reply::Noted);
        }
    }
    assert_eq!(soon(&mut node.client().await).await, None, "again");
}

/// A hook that says what it heard, and has the answer but has not said so yet.
async fn holds(node: &Running) -> (Client, Reply) {
    let mut hook = node.client().await;
    let request = Request::Wait {
        session: session(),
        conversation: None,
        says_heard: true,
    };
    let reply = in_time(hook.ask(&request)).await.unwrap();
    (hook, reply)
}

/// It may hold the answer back for long, as while pi makes a conversation shorter. When the node ends in that time,
/// nobody was told.
#[tokio::test]
async fn what_nobody_said_they_heard_is_told_again_after_a_start_of_the_node() {
    let root = tempfile::tempdir().unwrap();
    let folders = folders(&root);
    let node = start(&folders);
    let (mut api, _) = node.session("/src/api").await;
    let (web, name) = node.session("/src/web").await;
    send(&mut api, "web", "1", None).await;
    let (hook, heard) = holds(&node).await;
    assert_eq!(heard, mail(&[("api", 1)]));
    drop((api, web));
    node.stop();
    drop(hook);

    let node = start(&folders);
    let (mut api, _) = node.session("/src/api").await;
    let mut web = node.client().await;
    assert_eq!(enter(&mut web, "/src/web", Some(&name)).await, name);
    let (mut hook, heard) = holds(&node).await;
    assert_eq!(heard, mail(&[("api", 1)]));
    assert_eq!(hook.ask(&Request::Heard).await.unwrap(), Reply::Noted);
    drop(hook);
    // What was heard stays heard, and only the new one counts.
    send(&mut api, "web", "2", None).await;
    let (_, heard) = holds(&node).await;
    assert_eq!(heard, mail(&[("api", 1)]));
}

/// Without that word nobody can say that they did not hear it, so it counts as told with the answer.
#[tokio::test]
async fn what_a_hook_without_that_word_got_is_told_by_no_later_node() {
    let root = tempfile::tempdir().unwrap();
    let folders = folders(&root);
    let node = start(&folders);
    let (mut api, _) = node.session("/src/api").await;
    let (web, name) = node.session("/src/web").await;
    send(&mut api, "web", "1", None).await;
    let mut hook = node.client().await;
    assert_eq!(told(&mut hook).await, mail(&[("api", 1)]));
    drop((api, web));
    node.stop();
    drop(hook);

    let node = start(&folders);
    let mut web = node.client().await;
    assert_eq!(enter(&mut web, "/src/web", Some(&name)).await, name);
    assert_eq!(soon(&mut node.client().await).await, None);
}

/// Whoever goes without the word, before the answer or with it, holds up nobody after it.
#[tokio::test]
async fn one_that_goes_without_that_word_holds_up_nobody() {
    let root = tempfile::tempdir().unwrap();
    let node = start(&folders(&root));
    let (mut api, _) = node.session("/src/api").await;
    let (mut web, _) = node.session("/src/web").await;
    let early = timeout(Duration::from_millis(200), holds(&node)).await;
    assert!(early.is_err(), "{early:?}");
    until(&mut api, "web", Presence::Running).await;
    send(&mut api, "web", "1", None).await;
    for name in ["site", "front"] {
        let (hook, heard) = holds(&node).await;
        assert_eq!(heard, mail(&[("api", 1)]));
        // Its mailbox has another name by the time that it goes.
        let renamed = web.ask(&Request::Rename(name.parse().unwrap())).await;
        assert_eq!(renamed.unwrap(), Reply::Renamed(Renamed::Done));
        // And as long as it is there, that holds for the new name.
        let mut next = std::pin::pin!(holds(&node));
        let early = timeout(Duration::from_millis(3500), &mut next).await;
        assert!(early.is_err(), "{early:?}");
        drop(hook);
        let (_, heard) = next.await;
        assert_eq!(heard, mail(&[("api", 1)]));
    }
}

/// Whatever else one asks says that it has the answer before, also when it gets a no.
#[tokio::test]
async fn who_asks_something_else_has_heard_too() {
    let refused = Request::Wait {
        session: 1,
        conversation: None,
        says_heard: true,
    };
    let waits = [Request::WaitForMail, Request::WaitForNewestMail];
    for asks in [Request::Status, refused].into_iter().chain(waits) {
        let root = tempfile::tempdir().unwrap();
        let folders = folders(&root);
        let node = start(&folders);
        let (mut api, _) = node.session("/src/api").await;
        let (web, name) = node.session("/src/web").await;
        send(&mut api, "web", "1", None).await;
        let (mut hook, heard) = holds(&node).await;
        assert_eq!(heard, mail(&[("api", 1)]));
        // Two mailboxes of one process: a server that waits for one of them gets a no as well.
        hook.ask(&asks).await.unwrap();
        // It holds nothing back any more, although it is still there.
        send(&mut api, "web", "2", None).await;
        let (mut next, heard) = holds(&node).await;
        assert_eq!(heard, mail(&[("api", 1)]), "{asks:?}");
        assert_eq!(next.ask(&Request::Heard).await.unwrap(), Reply::Noted);
        drop((api, web));
        node.stop();
        drop((hook, next));

        let node = start(&folders);
        let mut web = node.client().await;
        assert_eq!(enter(&mut web, "/src/web", Some(&name)).await, name);
        assert_eq!(soon(&mut node.client().await).await, None, "{asks:?}");
    }
}

/// One mailbox waits for the one that is told of it, and no other does.
#[tokio::test]
async fn one_that_is_being_told_holds_up_no_other_mailbox() {
    let root = tempfile::tempdir().unwrap();
    let node = start(&folders(&root));
    let (mut api, _) = node.session("/src/api").await;
    let _web = node.session("/src/web").await;
    send(&mut api, "web", "1", None).await;
    let (_hook, heard) = holds(&node).await;
    assert_eq!(heard, mail(&[("api", 1)]));
    // The hooks of this process wait for its newest one.
    let _db = node.session("/src/db").await;
    send(&mut api, "db", "1", None).await;
    let (_other, heard) = holds(&node).await;
    assert_eq!(heard, mail(&[("api", 1)]));
}

/// One that is stopped says nothing and does not go. While nobody else waits, it may be busy for as long as it likes.
#[tokio::test]
async fn one_that_stays_silent_gives_way_after_a_minute() {
    let root = tempfile::tempdir().unwrap();
    let folders = folders(&root);
    let its = Node::start(&folders, None).await.unwrap();
    // In this runtime, where the time can be moved.
    let node = Running {
        folders,
        stop: None,
        thread: None,
    };
    let waits = Request::Wait {
        session: session(),
        conversation: None,
        says_heard: true,
    };
    let advance = async |seconds| {
        tokio::time::pause();
        tokio::time::advance(Duration::from_secs(seconds)).await;
        tokio::time::resume();
    };
    let test = async {
        let (mut api, _) = node.session("/src/api").await;
        let _web = node.session("/src/web").await;
        send(&mut api, "web", "1", None).await;
        let mut silent = node.client().await;
        assert_eq!(silent.ask(&waits).await.unwrap(), mail(&[("api", 1)]));
        advance(60 * 60).await;
        send(&mut api, "web", "2", None).await;

        let holds = |mut client: Client| {
            let waits = waits.clone();
            tokio::spawn(async move { (client.ask(&waits).await, client) })
        };
        let mut other = holds(node.client().await);
        for seconds in [0, 50] {
            advance(seconds).await;
            let early = timeout(Duration::from_millis(500), &mut other).await;
            assert!(early.is_err(), "{early:?}");
        }
        advance(11).await;
        let (heard, mut client) = in_time(other).await.unwrap();
        assert_eq!(heard.unwrap(), mail(&[("api", 2)]), "all of it");
        // The next one waits for this one, although the first has given way.
        send(&mut api, "web", "3", None).await;
        let mut third = holds(node.client().await);
        advance(5).await;
        let early = timeout(Duration::from_millis(500), &mut third).await;
        assert!(early.is_err(), "{early:?}");
        // The first goes on after all. Twice is better than never, but no more than that.
        assert_eq!(silent.ask(&Request::Heard).await.unwrap(), Reply::Noted);
        let early = timeout(Duration::from_millis(500), &mut third).await;
        assert!(early.is_err(), "{early:?}");
        assert_eq!(client.ask(&Request::Heard).await.unwrap(), Reply::Noted);
        let (heard, mut client) = in_time(third).await.unwrap();
        assert_eq!(heard.unwrap(), mail(&[("api", 1)]));
        assert_eq!(client.ask(&Request::Heard).await.unwrap(), Reply::Noted);
        assert_eq!(soon(&mut node.client().await).await, None);
    };
    tokio::select! {
        () = its.run(std::future::pending()) => panic!("the node ended"),
        () = test => {}
    }
}

/// Between two times that it wakes a session, it sleeps too, and does not look again and again.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn the_node_rests_while_a_session_gets_its_pause() {
    use rustix::time::{ClockId, clock_gettime};
    let root = tempfile::tempdir().unwrap();
    let folders = folders(&root);
    let its = Node::start(&folders, None).await.unwrap();
    // On this thread, which does nothing else.
    let node = Running {
        folders,
        stop: None,
        thread: None,
    };
    let worked = || {
        let time = clock_gettime(ClockId::ThreadCPUTime);
        Duration::new(time.tv_sec.unsigned_abs(), time.tv_nsec as u32)
    };
    let test = async {
        let (mut api, _) = node.session("/src/api").await;
        let _web = node.session("/src/web").await;
        for text in ["1", "2"] {
            send(&mut api, "web", text, None).await;
            let before = worked();
            let (mut hook, heard) = holds(&node).await;
            assert_eq!(heard, mail(&[("api", 1)]));
            assert_eq!(hook.ask(&Request::Heard).await.unwrap(), Reply::Noted);
            let took = worked() - before;
            assert!(took < Duration::from_millis(500), "{text}: {took:?}");
        }
    };
    tokio::select! {
        () = its.run(std::future::pending()) => panic!("the node ended"),
        () = test => {}
    }
}

/// No file of this process may grow any more: to the node this looks like a full disk.
#[cfg(target_os = "linux")]
fn fills_the_disk(folders: &Folders, is_full: bool) {
    use rustix::process::{Resource, getrlimit, setrlimit};
    let mut log = folders.database().into_os_string();
    log.push("-wal");
    let mut limit = getrlimit(Resource::Fsize);
    limit.current = is_full.then(|| std::fs::metadata(log).unwrap().len());
    setrlimit(Resource::Fsize, limit).unwrap();
}

#[cfg(target_os = "linux")]
#[tokio::test]
#[ignore = "a program for the test below"]
async fn full_disk() {
    let root = tempfile::tempdir().unwrap();
    let folders = folders(&root);
    let node = start(&folders);
    let (mut api, _) = node.session("/src/api").await;
    let (web, name) = node.session("/src/web").await;
    send(&mut api, "web", "1", None).await;
    fills_the_disk(&folders, true);
    let (mut hook, heard) = holds(&node).await;
    assert_eq!(heard, mail(&[("api", 1)]));
    assert_eq!(hook.ask(&Request::Heard).await.unwrap(), Reply::Noted);
    for _ in 0..2 {
        let again = timeout(Duration::from_millis(3500), holds(&node)).await;
        assert!(again.is_err(), "{again:?}");
        assert_eq!(soon(&mut node.client().await).await, None);
    }
    fills_the_disk(&folders, false);
    send(&mut api, "web", "2", None).await;
    let (mut hook, heard) = holds(&node).await;
    assert_eq!(heard, mail(&[("api", 1)]), "only the new one");
    assert_eq!(hook.ask(&Request::Heard).await.unwrap(), Reply::Noted);
    drop((api, web));
    node.stop();
    drop(hook);

    // Now it is written.
    let node = start(&folders);
    let mut web = node.client().await;
    assert_eq!(enter(&mut web, "/src/web", Some(&name)).await, name);
    assert_eq!(soon(&mut node.client().await).await, None);
    println!("all checked");
}

/// Each time is a turn on the account of the user, so mail that was heard must not come again and again because nobody
/// could write that down. In a process of its own, because the limit holds for the whole process.
#[cfg(target_os = "linux")]
#[test]
fn on_a_full_disk_the_same_mail_is_told_once() {
    // Without the trap, the first write past the limit ends the process.
    let run = std::process::Command::new("sh")
        .args(["-c", "trap '' XFSZ; exec \"$0\" \"$@\""])
        .arg(std::env::current_exe().unwrap())
        .args(["--exact", "full_disk", "--ignored", "--nocapture"])
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&run.stdout);
    let errors = String::from_utf8_lossy(&run.stderr);
    assert!(said.contains("all checked"), "{said}{errors}");
}

/// While one is being told, nobody else is: neither of that mail nor of what comes meanwhile. Then the next one hears
/// of all that nobody heard, and of nothing else.
#[tokio::test]
async fn nobody_else_is_told_while_one_has_not_said_that_it_heard() {
    for says_it in [true, false] {
        let root = tempfile::tempdir().unwrap();
        let node = start(&folders(&root));
        let (mut api, _) = node.session("/src/api").await;
        let _web = node.session("/src/web").await;
        send(&mut api, "web", "0", None).await;
        let (mut hook, _) = holds(&node).await;
        assert_eq!(hook.ask(&Request::Heard).await.unwrap(), Reply::Noted);
        drop(hook);

        send(&mut api, "web", "1", None).await;
        let (mut hook, heard) = holds(&node).await;
        assert_eq!(heard, mail(&[("api", 1)]));
        send(&mut api, "web", "2", None).await;
        let mut next = std::pin::pin!(holds(&node));
        let early = timeout(Duration::from_millis(3500), &mut next).await;
        assert!(early.is_err(), "{early:?}");
        if says_it {
            assert_eq!(hook.ask(&Request::Heard).await.unwrap(), Reply::Noted);
        } else {
            drop(hook);
        }
        let (_, heard) = next.await;
        let number = if says_it { 1 } else { 2 };
        assert_eq!(heard, mail(&[("api", number)]), "{says_it}");
    }
}

/// The mailbox that a session takes the name of may have mail of its own, older than what the session is being told.
/// Nobody was told of that.
#[tokio::test]
async fn what_was_heard_is_only_what_was_told_also_after_a_rename() {
    let root = tempfile::tempdir().unwrap();
    let node = start(&folders(&root));
    let (mut api, _) = node.session("/src/api").await;
    let (mut web, _) = node.session("/src/web").await;
    let (other, name) = node.session("/src/web").await;
    drop(other);
    until(&mut api, name.as_str(), Presence::Away).await;
    send(&mut api, name.as_str(), "for the other", None).await;
    send(&mut api, "web", "1", None).await;
    let (mut hook, heard) = holds(&node).await;
    assert_eq!(heard, mail(&[("api", 1)]));
    let renamed = web.ask(&Request::Rename(name)).await.unwrap();
    assert_eq!(renamed, Reply::Renamed(Renamed::Done));
    assert_eq!(hook.ask(&Request::Heard).await.unwrap(), Reply::Noted);
    drop(hook);
    let (_, heard) = holds(&node).await;
    assert_eq!(heard, mail(&[("api", 1)]));
}

#[tokio::test]
async fn a_newer_hook_takes_over() {
    let root = tempfile::tempdir().unwrap();
    let node = start(&folders(&root));
    let (mut api, _) = node.session("/src/api").await;
    let _web = node.session("/src/web").await;
    let (mut old, mut new) = (node.client().await, node.client().await);
    let request = Request::Wait {
        session: session(),
        conversation: None,
        says_heard: false,
    };
    let mut waits = std::pin::pin!(old.ask(&request));
    let early = tokio::time::timeout(Duration::from_millis(100), &mut waits).await;
    assert!(early.is_err(), "{early:?}");
    let (old, new) = tokio::join!(in_time(waits), async {
        let mut new = std::pin::pin!(new.ask(&request));
        let early = tokio::time::timeout(Duration::from_millis(100), &mut new).await;
        assert!(early.is_err(), "{early:?}");
        send(&mut api, "web", "hello", None).await;
        in_time(new).await
    });
    assert_eq!(old.unwrap(), Reply::Replaced);
    assert_eq!(new.unwrap(), mail(&[("api", 1)]));
}

/// Both answer each other, `first` begins, until the last message has this depth. Its id.
async fn talk(first: (&mut Client, &str), second: (&mut Client, &str), depth: u32) -> MessageId {
    let mut last = send(first.0, second.1, "0", None).await.id;
    let (mut from, mut to) = (second, first);
    for number in 1..=depth {
        let waiting = inbox(from.0).await;
        assert_eq!(waiting.last().unwrap().message.id, last);
        let sent = send(from.0, to.1, &number.to_string(), Some(last)).await;
        assert!(!sent.too_deep, "{number}");
        last = sent.id;
        std::mem::swap(&mut from, &mut to);
    }
    last
}

#[tokio::test]
async fn after_20_replies_in_a_row_a_message_arrives_but_wakes_nobody() {
    let root = tempfile::tempdir().unwrap();
    let node = start(&folders(&root));
    let (mut api, _) = node.session("/src/api").await;
    let (mut web, _) = node.session("/src/web").await;
    let to_api = talk((&mut api, "api"), (&mut web, "web"), 19).await;
    let last = talk((&mut web, "web"), (&mut api, "api"), 20).await;
    inbox(&mut api).await;

    let deepest = send(&mut api, "web", "20", Some(to_api)).await;
    assert!(!deepest.too_deep);
    let mut hook = node.client().await;
    assert_eq!(told(&mut hook).await, mail(&[("api", 1)]));

    let request = Request::Send {
        to: vec![("web".parse().unwrap(), MessageId::random())],
        text: Text::from("21"),
        content_type: None,
        in_reply_to: Some(last),
        forward: None,
        no_hurry: false,
        quiet: Vec::new(),
    };
    // The second time the client did not hear the answer, and the first has ended what it answers.
    for expected in [Acked::Now, Acked::Before] {
        match api.ask(&request).await.unwrap() {
            Reply::Sent {
                outcomes,
                answered,
                too_deep,
                ..
            } => {
                assert_eq!(outcomes[0].state, Sent::Delivered);
                assert_eq!(answered, Some(expected));
                assert!(too_deep);
            }
            other => panic!("{other:?}"),
        }
    }
    let mut hook = node.client().await;
    assert_eq!(soon(&mut hook).await, None);
    let unread = at_prompt(&node).await;
    assert_eq!(unread, mail(&[("api", 2)]), "the next prompt mentions both");

    drop(hook);
    until(&mut api, "web", Presence::Running).await;
    // One that answers nothing begins again. The one before it was announced to nobody, and is in the
    // same inbox.
    assert!(!send(&mut api, "web", "new", None).await.too_deep);
    let mut hook = node.client().await;
    assert_eq!(told(&mut hook).await, mail(&[("api", 2)]));
    let waiting = inbox(&mut web).await;
    assert_eq!(texts(&waiting), ["20", "21", "new"]);
    let depths: Vec<_> = waiting.iter().map(|one| one.message.depth).collect();
    assert_eq!(depths, [20, 21, 0]);
}

fn to_all(id: MessageId, text: &str) -> Request {
    Request::Broadcast {
        id,
        text: Text::from(text),
        content_type: None,
    }
}

/// Who got a copy, with its id. Each is delivered.
async fn broadcast(client: &mut Client, request: &Request) -> Vec<(String, MessageId)> {
    match client.ask(request).await.unwrap() {
        Reply::Broadcast(copies) => {
            let copies = copies.into_iter().map(|(name, copy)| {
                assert_eq!((copy.state, copy.reason), (Sent::Delivered, None), "{name}");
                (name.to_string(), copy.id)
            });
            copies.collect()
        }
        other => panic!("{other:?}"),
    }
}

fn to_several(names: &[&str], answers: Option<MessageId>) -> Request {
    Request::Send {
        to: names
            .iter()
            .map(|name| (name.parse().unwrap(), MessageId::random()))
            .collect(),
        text: Text::from("hello"),
        content_type: None,
        in_reply_to: answers,
        forward: None,
        no_hurry: false,
        quiet: Vec::new(),
    }
}

async fn rejected(client: &mut Client, request: &Request) -> String {
    match client.ask(request).await.unwrap() {
        Reply::Rejected(reason) => reason,
        other => panic!("{other:?}"),
    }
}

fn names(copies: &[(String, MessageId)]) -> Vec<&str> {
    copies.iter().map(|(name, _)| name.as_str()).collect()
}

#[tokio::test]
async fn d18_a_broadcast_reaches_every_live_session_and_wakes_none() {
    let root = tempfile::tempdir().unwrap();
    let node = start(&folders(&root));
    let (gone, _) = node.session("/src/gone").await;
    drop(gone);
    let (mut api, _) = node.session("/src/api").await;
    until(&mut api, "gone", Presence::Away).await;
    let (mut db, _) = node.session("/src/db").await;
    let (mut web, _) = node.session("/src/web").await;
    let mut hook = node.client().await;
    let request = to_all(MessageId::random(), "I restart the database");
    let (heard, copies) = tokio::join!(soon(&mut hook), async {
        until(&mut api, "web", Presence::Listening).await;
        broadcast(&mut api, &request).await
    });
    assert_eq!(heard, None);
    assert_eq!(
        names(&copies),
        ["db", "web"],
        "neither its sender nor one that is away"
    );
    let unread = at_prompt(&node).await;
    assert_eq!(unread, mail(&[("api", 1)]), "the next prompt mentions it");
    drop(hook);
    until(&mut api, "web", Presence::Running).await;

    // One that wakes comes too, and `inbox` then lists both.
    send(&mut api, "web", "are you there?", None).await;
    let heard = told(&mut node.client().await).await;
    assert_eq!(heard, mail(&[("api", 2)]));
    let waiting = inbox(&mut web).await;
    assert_eq!(
        texts(&waiting),
        ["I restart the database", "are you there?"]
    );
    let kinds: Vec<_> = waiting.iter().map(|one| one.message.broadcast).collect();
    assert_eq!(kinds, [Some(Broadcast::Quiet), None]);
    assert!(inbox(&mut api).await.is_empty());

    // Each copy is a message of its own. An answer goes to its sender and wakes that one.
    assert_eq!(waiting[0].message.id, copies[1].1);
    let answer = send(&mut web, "api", "wait a minute", Some(copies[1].1)).await;
    assert_eq!(answer.answered, Some(Acked::Now));
    assert_eq!(texts(&inbox(&mut api).await), ["wait a minute"]);
    let waiting = inbox(&mut db).await;
    assert_eq!(waiting[0].message.id, copies[0].1);
    assert_eq!(texts(&waiting), ["I restart the database"]);
}

/// The sessions have changed when it asks again, because it did not hear the answer.
#[tokio::test]
async fn d19_who_gets_a_broadcast_is_fixed_when_it_is_sent() {
    let root = tempfile::tempdir().unwrap();
    let folders = folders(&root);
    let node = start(&folders);
    let (mut api, _) = node.session("/src/api").await;
    let (db, _) = node.session("/src/db").await;
    let (mut web, _) = node.session("/src/web").await;
    let request = to_all(MessageId::random(), "hello");
    let first = broadcast(&mut api, &request).await;
    assert_eq!(names(&first), ["db", "web"]);
    drop(db);
    let (mut late, _) = node.session("/src/late").await;
    assert_eq!(broadcast(&mut api, &request).await, first);
    assert!(inbox(&mut late).await.is_empty());
    assert_eq!(texts(&inbox(&mut web).await), ["hello"], "one copy");
    let other = to_all(MessageId::random(), "again");
    let other = broadcast(&mut late, &other).await;
    assert!(names(&other).contains(&"api"), "{other:?}");
    drop((api, web, late));
    node.stop();

    // Also after a restart, when nobody else is back yet.
    let node = start_with(&folders, |node| node);
    let (mut api, name) = node.session("/src/api").await;
    assert_eq!(name.as_str(), "api");
    assert_eq!(broadcast(&mut api, &request).await, first);
}

#[tokio::test]
async fn a_broadcast_to_too_many_or_to_nobody_does_nothing() {
    let root = tempfile::tempdir().unwrap();
    let node = start(&folders(&root));
    let (mut api, _) = node.session("/src/api").await;
    let request = to_all(MessageId::random(), "hello");
    let why = rejected(&mut api, &request).await;
    assert!(why.contains("no other session"), "{why}");

    let mut others = Vec::new();
    for number in 0..=BROADCAST_MAX {
        others.push(node.session(&format!("/src/s{number}")).await.0);
    }
    let why = rejected(&mut api, &request).await;
    let (count, most) = (BROADCAST_MAX + 1, BROADCAST_MAX);
    assert!(why.contains(&format!("{count} sessions")), "{why}");
    assert!(why.contains(&format!("at most {most}")), "{why}");
    assert!(why.contains("wakes them"), "{why}");
    assert!(inbox(&mut others[0]).await.is_empty());

    drop(others.pop());
    let last = format!("s{BROADCAST_MAX}");
    until(&mut api, &last, Presence::Away).await;
    assert_eq!(broadcast(&mut api, &request).await.len(), BROADCAST_MAX);
}

#[tokio::test]
async fn a_broadcast_that_is_too_long_does_nothing() {
    let root = tempfile::tempdir().unwrap();
    let folders = folders(&root);
    folders.prepare().unwrap();
    fs::write(
        folders.config.join("config.toml"),
        "message_max_bytes = 5\n",
    )
    .unwrap();
    let node = start(&folders);
    let (mut api, _) = node.session("/src/api").await;
    let (mut web, _) = node.session("/src/web").await;
    let why = rejected(&mut api, &to_all(MessageId::random(), "123456")).await;
    assert!(why.contains("6 bytes"), "{why}");
    broadcast(&mut api, &to_all(MessageId::random(), "12345")).await;
    assert_eq!(texts(&inbox(&mut web).await), ["12345"]);
}

/// It would reach only those who are back already, and look as if it had reached all.
#[tokio::test]
async fn a_node_that_has_just_started_sends_no_broadcast() {
    let root = tempfile::tempdir().unwrap();
    let node = start_with(&folders(&root), |node| node);
    let (mut api, _) = node.session("/src/api").await;
    let (mut web, _) = node.session("/src/web").await;
    let why = rejected(&mut api, &to_all(MessageId::random(), "hello")).await;
    assert!(why.contains("just started"), "{why}");
    assert!(inbox(&mut web).await.is_empty());
    assert_eq!(
        send(&mut api, "web", "1", None).await.state,
        Sent::Delivered
    );
}

#[tokio::test]
async fn a_broadcast_ends_after_24_hours_or_sooner() {
    const HOUR: Duration = Duration::from_secs(60 * 60);
    for (config, lives) in [("", 24 * HOUR), ("message_ttl = \"2h\"\n", 2 * HOUR)] {
        let root = tempfile::tempdir().unwrap();
        let folders = folders(&root);
        folders.prepare().unwrap();
        fs::write(folders.config.join("config.toml"), config).unwrap();
        let node = start(&folders);
        let (mut api, _) = node.session("/src/api").await;
        let (web, name) = node.session("/src/web").await;
        broadcast(&mut api, &to_all(MessageId::random(), "hello")).await;
        drop((api, web));
        node.stop();
        for (later, left) in [(lives - HOUR, 1), (lives + HOUR, 0)] {
            let key = store_key(&folders, None).unwrap();
            let store = Store::open(&folders.database(), &key).await.unwrap();
            let store = store.with_clock(move || SystemTime::now() + later);
            let unread = store.unread(&name).await.unwrap();
            assert_eq!(unread.from.len(), left, "{config:?} after {later:?}");
        }
    }
}

/// Otherwise the mail would count as announced, although nobody heard it.
#[tokio::test]
async fn a_hook_that_is_gone_hears_nothing_and_the_next_one_does() {
    let root = tempfile::tempdir().unwrap();
    let node = start(&folders(&root));
    let (mut api, _) = node.session("/src/api").await;
    let _web = node.session("/src/web").await;
    let mut hook = node.client().await;
    assert_eq!(soon(&mut hook).await, None);
    assert_eq!(presence(&mut api, "web").await, Presence::Listening);
    drop(hook);
    until(&mut api, "web", Presence::Running).await;
    send(&mut api, "web", "hello", None).await;
    let heard = told(&mut node.client().await).await;
    assert_eq!(heard, mail(&[("api", 1)]));
}

#[tokio::test]
async fn a_hook_speaks_only_for_a_session_that_started_it() {
    let root = tempfile::tempdir().unwrap();
    let node = start(&folders(&root));
    let _web = node.session("/src/web").await;
    let mut other = std::process::Command::new("sleep")
        .arg("60")
        .spawn()
        .unwrap();
    let below = other.id().cast_signed();
    let itself = std::process::id().cast_signed();
    let mut hook = node.client().await;
    for session in [below, itself, 1, 0, -1, i32::MAX] {
        for request in [
            Request::Wait {
                session,
                conversation: None,
                says_heard: false,
            },
            Request::Unread {
                session,
                conversation: None,
            },
            Request::InConversation {
                session,
                conversation: "mine".into(),
            },
            Request::Titled {
                session,
                title: "mine".into(),
            },
            Request::Called {
                session,
                conversation: "mine".into(),
                title: "mine".into(),
            },
        ] {
            let reply = hook.ask(&request).await.unwrap();
            assert!(matches!(reply, Reply::Failed(_)), "{session}: {reply:?}");
        }
    }
    other.kill().unwrap();
    other.wait().unwrap();
    // Nobody got another name by that.
    let (mut other, name) = node.session("/src/web").await;
    assert_eq!(name.as_str(), "web-2");
    assert_eq!(presence(&mut other, "web").await, Presence::Running);
}

fn forward(to: &str, held: MessageId, comment: &str) -> Request {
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

async fn forwarded(client: &mut Client, request: &Request) -> Sent {
    match client.ask(request).await.unwrap() {
        Reply::Sent { outcomes, .. } => outcomes[0].state,
        other => panic!("{other:?}"),
    }
}

async fn start_with_config(root: &TempDir, config: &str) -> Running {
    let folders = folders(root);
    folders.prepare().unwrap();
    fs::write(folders.config.join("config.toml"), config).unwrap();
    start(&folders)
}

/// A forward is a new message, with the comment of the one who passes it on. What it holds is the
/// original, with its author's signature, and the original stays where it was.
#[tokio::test]
async fn a_forward_holds_the_message_as_its_author_wrote_it() {
    let root = tempfile::tempdir().unwrap();
    let node = start(&folders(&root));
    let (mut api, _) = node.session("/src/api").await;
    let (mut web, _) = node.session("/src/web").await;
    let (mut db, _) = node.session("/src/db").await;
    let sent = send(&mut api, "web", "the tests pass", None).await;
    let original = inbox(&mut web).await.remove(0).message;

    let request = forward("db", sent.id, "see what api says");
    assert_eq!(forwarded(&mut web, &request).await, Sent::Delivered);
    let waiting = inbox(&mut db).await;
    assert_eq!(texts(&waiting), ["see what api says"]);
    let message = &waiting[0].message;
    assert_eq!(message.from.as_str(), "web");
    assert_ne!(message.id, sent.id);
    assert_eq!(message.in_reply_to, None);
    assert_eq!(message.forward.as_deref(), Some(&original));
    assert!(message.clone().verify().is_ok());
    // It answers nothing, so the original waits still.
    assert_eq!(texts(&inbox(&mut web).await), ["the tests pass"]);

    let request = forward("api", message.id, "it came back to you");
    assert_eq!(forwarded(&mut db, &request).await, Sent::Delivered);
    let waiting = inbox(&mut api).await;
    let chain = waiting[0].message.forward.as_deref().unwrap();
    assert_eq!(chain.forward.as_deref(), Some(&original));
    assert_eq!(waiting[0].message.hops(), 2);
}

/// Only what waits in the forwarder's own mailbox: once it has ended, its text is gone.
#[tokio::test]
async fn only_a_message_that_waits_in_its_own_mailbox_can_be_forwarded() {
    let root = tempfile::tempdir().unwrap();
    let node = start(&folders(&root));
    let (mut api, _) = node.session("/src/api").await;
    let (mut web, _) = node.session("/src/web").await;
    let (mut db, _) = node.session("/src/db").await;
    let sent = send(&mut api, "web", "the tests pass", None).await;
    let unknown = MessageId::random();

    for (who, client, id) in [
        ("never there", &mut web, unknown),
        ("another's", &mut db, sent.id),
        ("its own, sent", &mut api, sent.id),
    ] {
        let why = rejected(client, &forward("db", id, "see")).await;
        assert!(why.contains(&id.to_string()), "{who}: {why}");
        assert!(why.contains("mailbox"), "{who}: {why}");
    }
    let waiting = inbox(&mut web).await;
    ack(&mut web, &waiting[0]).await;
    let why = rejected(&mut web, &forward("db", sent.id, "see")).await;
    assert!(why.contains("ended") && why.contains("deleted"), "{why}");
    assert!(inbox(&mut db).await.is_empty());
}

#[tokio::test]
async fn a_forward_answers_nothing() {
    let root = tempfile::tempdir().unwrap();
    let node = start(&folders(&root));
    let (mut api, _) = node.session("/src/api").await;
    let (mut web, _) = node.session("/src/web").await;
    let sent = send(&mut api, "web", "the tests pass", None).await;
    let Request::Send {
        to,
        text,
        forward: held,
        ..
    } = forward("api", sent.id, "see")
    else {
        unreachable!()
    };
    let both = Request::Send {
        to,
        text,
        content_type: None,
        in_reply_to: Some(sent.id),
        forward: held,
        no_hurry: false,
        quiet: Vec::new(),
    };
    let why = rejected(&mut web, &both).await;
    assert!(
        why.contains("in_reply_to") && why.contains("forward"),
        "{why}"
    );
    assert_eq!(texts(&inbox(&mut web).await), ["the tests pass"]);
}

/// The setting of this machine: a chain one deeper is not sent.
#[tokio::test]
async fn a_chain_deeper_than_the_setting_is_not_sent() {
    let root = tempfile::tempdir().unwrap();
    let node = start_with_config(&root, "forward_hops_max = 2\n").await;
    let (mut api, _) = node.session("/src/api").await;
    let (mut web, _) = node.session("/src/web").await;
    let first = send(&mut api, "web", "0", None).await.id;
    inbox(&mut web).await;
    assert_eq!(
        forwarded(&mut web, &forward("api", first, "1")).await,
        Sent::Delivered
    );
    let one = inbox(&mut api).await[0].message.id;
    assert_eq!(
        forwarded(&mut api, &forward("web", one, "2")).await,
        Sent::Delivered
    );
    let two = inbox(&mut web).await.last().unwrap().message.clone();
    assert_eq!(two.hops(), 2);
    let why = rejected(&mut web, &forward("api", two.id, "3")).await;
    assert!(
        why.contains("forward_hops_max") && why.contains('2'),
        "{why}"
    );
}

/// The text of every message in the chain counts, or a chain could hold many times the limit.
#[tokio::test]
async fn the_whole_chain_counts_against_the_size_limit() {
    let root = tempfile::tempdir().unwrap();
    let node = start_with_config(&root, "message_max_bytes = 10\n").await;
    let (mut api, _) = node.session("/src/api").await;
    let (mut web, _) = node.session("/src/web").await;
    let (mut db, _) = node.session("/src/db").await;
    let sent = send(&mut api, "web", "123456", None).await;
    assert_eq!(sent.state, Sent::Delivered);
    inbox(&mut web).await;
    let request = forward("db", sent.id, "1234");
    assert_eq!(forwarded(&mut web, &request).await, Sent::Delivered);
    let why = rejected(&mut web, &forward("db", sent.id, "12345")).await;
    assert!(why.contains("11 bytes") && why.contains("10"), "{why}");
    assert_eq!(inbox(&mut db).await.len(), 1);
}

/// Asked again, it says what the first time did, also once what it passed on has ended.
#[tokio::test]
async fn a_forward_asked_again_says_what_the_first_did() {
    let root = tempfile::tempdir().unwrap();
    let node = start(&folders(&root));
    let (mut api, _) = node.session("/src/api").await;
    let (mut web, _) = node.session("/src/web").await;
    let (mut db, _) = node.session("/src/db").await;
    send(&mut api, "web", "the tests pass", None).await;
    let waiting = inbox(&mut web).await;
    let request = forward("db", waiting[0].message.id, "see");
    assert_eq!(forwarded(&mut web, &request).await, Sent::Delivered);
    ack(&mut web, &waiting[0]).await;
    assert_eq!(forwarded(&mut web, &request).await, Sent::Delivered);
    assert_eq!(inbox(&mut db).await.len(), 1);
}

/// Its setting is applied again when a forward that waited is handed over: it may be lower by then.
#[tokio::test]
async fn a_forward_that_waited_meets_the_setting_of_when_it_is_handed_over() {
    let root = tempfile::tempdir().unwrap();
    let folders = folders(&root);
    folders.prepare().unwrap();
    let config = folders.config.join("config.toml");
    fs::write(&config, "mailbox_max_messages = 1\nforward_hops_max = 2\n").unwrap();
    let node = start(&folders);
    let (mut api, _) = node.session("/src/api").await;
    let (mut web, _) = node.session("/src/web").await;
    let (db, _) = node.session("/src/db").await;
    let first = send(&mut api, "web", "0", None).await.id;
    inbox(&mut web).await;
    forwarded(&mut web, &forward("api", first, "1")).await;
    let one = inbox(&mut api).await[0].message.id;
    send(&mut web, "db", "fills it", None).await;
    let request = forward("db", one, "2");
    assert_eq!(forwarded(&mut api, &request).await, Sent::Queued);
    drop((api, web, db));
    node.stop();

    fs::write(&config, "mailbox_max_messages = 1\nforward_hops_max = 1\n").unwrap();
    let node = start(&folders);
    let (mut api, _) = node.session("/src/api").await;
    let (mut db, _) = node.session("/src/db").await;
    let waiting = inbox(&mut db).await;
    assert_eq!(texts(&waiting), ["fills it"]);
    ack(&mut db, &waiting[0]).await;
    match api.ask(&request).await.unwrap() {
        Reply::Sent { outcomes, .. } => {
            let outcome = &outcomes[0];
            assert_eq!(outcome.state, Sent::Refused);
            assert_eq!(outcome.reason, Some(Refusal::TooDeep.into()));
        }
        other => panic!("{other:?}"),
    }
    assert!(inbox(&mut db).await.is_empty());
}

async fn resume(client: &mut Client, folder: &str, conversation: &str) -> SessionName {
    comes_back(client, folder, None, conversation).await
}

/// It says which mailbox it had, as after a restart of the node.
async fn comes_back(
    client: &mut Client,
    folder: &str,
    before: Option<&str>,
    conversation: &str,
) -> SessionName {
    let request = enter_for(folder, before, conversation, false);
    match client.ask(&request).await.unwrap() {
        Reply::Entered(name) => name,
        other => panic!("{other:?}"),
    }
}

fn this_test() -> Process {
    Process::with(std::process::id().cast_signed()).unwrap()
}

/// Of a client in this test, or of `Programs`.
fn enter_for(
    folder: &str,
    before: Option<&str>,
    conversation: &str,
    stands_for_it: bool,
) -> Request {
    let test = this_test();
    Request::Enter {
        folder: folder.into(),
        before: before.map(|name| name.parse().unwrap()),
        conversation: Some(conversation.into()),
        window: None,
        agent: None,
        shares_parent: false,
        starters: Some(Starters {
            server: test,
            of_server: test,
            of_session: stands_for_it.then_some(test),
        }),
        is_certain: false,
    }
}

#[tokio::test]
async fn sessions_of_one_folder_come_back_to_their_mailboxes_in_any_order() {
    let root = tempfile::tempdir().unwrap();
    let folders = folders(&root);
    let node = start(&folders);
    let (mut one, mut two) = (node.client().await, node.client().await);
    assert_eq!(resume(&mut one, "/src/web", "1").await.as_str(), "web");
    assert_eq!(resume(&mut two, "/src/web", "2").await.as_str(), "web-2");
    let (mut api, _) = node.session("/src/api").await;
    send(&mut api, "web-2", "for the second", None).await;
    drop((one, two, api));
    node.stop();

    let node = start(&folders);
    let (mut one, mut two) = (node.client().await, node.client().await);
    assert_eq!(resume(&mut two, "/src/web", "2").await.as_str(), "web-2");
    assert_eq!(resume(&mut one, "/src/web", "1").await.as_str(), "web");
    assert_eq!(inbox(&mut two).await.len(), 1);
    assert!(inbox(&mut one).await.is_empty());
}

/// What a hook of this process asks.
fn waits(conversation: &str) -> Request {
    Request::Wait {
        session: session(),
        conversation: Some(conversation.into()),
        says_heard: false,
    }
}

/// The hook of the newest session of this process says which conversation that has now. It may hear of mail.
async fn has_now(node: &Running, conversation: &str) {
    let mut hook = node.client().await;
    if let Ok(heard) = timeout(Duration::from_millis(200), hook.ask(&waits(conversation))).await {
        assert!(matches!(heard, Ok(Reply::Unread(_))), "{heard:?}");
    }
}

/// What the hook at a prompt tells the agent about its name.
async fn went_to(node: &Running) -> Option<String> {
    match at_prompt(node).await {
        Reply::Unread(unread) => {
            assert_eq!(unread.titled, None, "it would hear its name twice");
            unread.went_to.map(|name| name.to_string())
        }
        other => panic!("{other:?}"),
    }
}

/// The same, if the name is from the title of the session.
async fn titled(node: &Running) -> Option<String> {
    match at_prompt(node).await {
        Reply::Unread(unread) => {
            assert_eq!(unread.went_to, None, "it did not go anywhere");
            unread.titled.map(|name| name.to_string())
        }
        other => panic!("{other:?}"),
    }
}

fn called(title: &str) -> Request {
    called_in("1", title)
}

fn called_in(conversation: &str, title: &str) -> Request {
    Request::Called {
        session: session(),
        conversation: conversation.into(),
        title: title.into(),
    }
}

/// A process may have several sessions, and the title is that of one conversation.
#[tokio::test]
async fn a_title_is_for_the_session_that_has_its_conversation() {
    let root = tempfile::tempdir().unwrap();
    let node = start(&folders(&root));
    let (mut api, _) = node.session("/src/api").await;
    let (mut web, mut docs) = (node.client().await, node.client().await);
    assert_eq!(resume(&mut web, "/src/web", "1").await.as_str(), "web");
    assert_eq!(resume(&mut docs, "/src/docs", "2").await.as_str(), "docs");
    let mut hook = node.client().await;
    assert_eq!(
        hook.ask(&called_in("1", "Front")).await.unwrap(),
        Reply::Noted
    );
    assert_eq!(others(&mut api).await, ["docs", "front"]);
    let other = hook.ask(&called_in("3", "Back")).await.unwrap();
    assert!(matches!(other, Reply::Failed(_)), "{other:?}");
    assert_eq!(others(&mut api).await, ["docs", "front"]);
}

/// A hook that waits passes the title on, and has no way to say anything to the session without waking it.
#[tokio::test]
async fn a_session_that_got_the_name_of_its_title_while_idle_hears_it_at_the_next_prompt() {
    let root = tempfile::tempdir().unwrap();
    let node = start(&folders(&root));
    let mut hook = node.client().await;
    // Not `Noted`: whoever asks has to ask again.
    let early = in_time(hook.ask(&called("Front"))).await.unwrap();
    assert!(matches!(early, Reply::Failed(_)), "{early:?}");
    let (mut api, _) = node.session("/src/api").await;
    let (mut web, _) = node.session("/src/web").await;
    has_now(&node, "1").await;
    for _ in 0..2 {
        assert_eq!(hook.ask(&called("Front")).await.unwrap(), Reply::Noted);
        assert_eq!(others(&mut api).await, ["front"]);
    }
    assert_eq!(titled(&node).await.as_deref(), Some("front"));
    assert_eq!(titled(&node).await, None, "once");
    // The hook at a prompt knows the title too, and then can say where the name is from.
    assert_eq!(hook.ask(&called("Back")).await.unwrap(), Reply::Noted);
    let title = Request::Titled {
        session: session(),
        title: "Back".into(),
    };
    let said = Reply::Titled(Some("back".parse().unwrap()));
    assert_eq!(hook.ask(&title).await.unwrap(), said);
    assert_eq!(hook.ask(&title).await.unwrap(), Reply::Titled(None), "once");
    assert_eq!(titled(&node).await, None);
    // One that has a name already is not taken over, and one that was chosen stays.
    assert_eq!(hook.ask(&called("api")).await.unwrap(), Reply::Noted);
    assert_eq!(titled(&node).await.as_deref(), Some("api-2"));
    let mine = Request::Rename("mine".parse().unwrap());
    web.ask(&mine).await.unwrap();
    assert_eq!(hook.ask(&called("Front")).await.unwrap(), Reply::Noted);
    assert_eq!(others(&mut api).await, ["mine"]);
    assert_eq!(titled(&node).await, None);
}

/// It goes back to a conversation from before. The hook that waits says so, and passes the title of that one on, on another
/// connection, which may be the faster one.
#[tokio::test]
async fn a_title_names_no_mailbox_but_that_of_its_conversation() {
    let root = tempfile::tempdir().unwrap();
    let node = start(&folders(&root));
    let (mut api, _) = node.session("/src/api").await;
    let mut hook = node.client().await;
    let mut web = node.client().await;
    resume(&mut web, "/src/web", "1").await;
    has_now(&node, "1").await;
    assert_eq!(hook.ask(&called("front")).await.unwrap(), Reply::Noted);
    send(&mut api, "front", "for the first", None).await;
    let old = std::mem::replace(&mut web, node.client().await);
    let second = resume(&mut web, "/src/web", "2").await;
    drop(old);
    until(&mut api, "front", Presence::Away).await;
    has_now(&node, "2").await;
    let before = others(&mut api).await;
    assert_eq!(before, ["front", second.as_str()]);
    let early = hook.ask(&called("front")).await.unwrap();
    assert!(matches!(early, Reply::Failed(_)), "{early:?}");
    assert_eq!(others(&mut api).await, before);
    has_now(&node, "1").await;
    assert_eq!(hook.ask(&called("front")).await.unwrap(), Reply::Noted);
    assert_eq!(inbox(&mut web).await.len(), 1, "it is in the first one");
    assert!(others(&mut api).await.contains(&"front".into()));
    // One that still waits from before does not name it either.
    let old = hook.ask(&called_in("2", "other")).await.unwrap();
    assert!(matches!(old, Reply::Failed(_)), "{old:?}");
    assert!(!others(&mut api).await.contains(&"other".into()));
}

/// Every mailbox but the one of this client, by name.
async fn own_id(client: &mut Client) -> MailboxId {
    match client.ask(&Request::Mailboxes).await.unwrap() {
        Reply::Mailboxes { own: (_, id), .. } => id,
        other => panic!("{other:?}"),
    }
}

async fn origins(client: &mut Client) -> Vec<(String, String, bool)> {
    match client.ask(&Request::Mailboxes).await.unwrap() {
        Reply::Mailboxes { origins, .. } => {
            let all = origins.into_iter();
            let all = all.map(|(name, its)| (name.to_string(), its.folder, its.came_at.is_some()));
            all.collect()
        }
        other => panic!("{other:?}"),
    }
}

/// Of one whose session has gone nobody asks which it is, and the session that asks knows its own folder.
#[tokio::test]
async fn who_asks_hears_the_folders_of_the_others_that_run() {
    let root = tempfile::tempdir().unwrap();
    let node = start(&folders(&root));
    let (mut api, _) = node.session("/src/api").await;
    let (web, _) = node.session("/src/web").await;
    let (_docs, _) = node.session("/src/docs").await;
    let its = |name: &str| (name.to_owned(), format!("/src/{name}"), true);
    assert_eq!(origins(&mut api).await, [its("docs"), its("web")]);
    drop(web);
    until(&mut api, "web", Presence::Away).await;
    assert_eq!(origins(&mut api).await, [its("docs")]);
}

async fn others(client: &mut Client) -> Vec<String> {
    match client.ask(&Request::Who).await.unwrap() {
        Reply::Who { others, .. } => others.iter().map(|(name, _)| name.to_string()).collect(),
        other => panic!("{other:?}"),
    }
}

/// After a `/clear` it is the same session. Whoever goes on with the conversation from before gets it too.
#[tokio::test]
async fn both_conversations_of_a_session_that_was_cleared_lead_to_its_mailbox() {
    let root = tempfile::tempdir().unwrap();
    let node = start(&folders(&root));
    let (mut api, _) = node.session("/src/api").await;
    let (mut one, mut two) = (node.client().await, node.client().await);
    resume(&mut one, "/src/web", "1").await;
    assert_eq!(resume(&mut two, "/src/web", "2").await.as_str(), "web-2");
    has_now(&node, "cleared").await;
    drop((one, two));
    for conversation in ["2", "cleared", "2"] {
        for name in ["web", "web-2"] {
            until(&mut api, name, Presence::Away).await;
        }
        let mut two = node.client().await;
        let name = resume(&mut two, "/src/web", conversation).await;
        assert_eq!(name.as_str(), "web-2", "{conversation}");
    }
}

/// `claude --continue` tells its MCP server a new conversation, and only its hooks the one that it goes on with.
#[tokio::test]
async fn a_session_goes_to_the_mailbox_of_the_conversation_that_its_hook_names() {
    let root = tempfile::tempdir().unwrap();
    let folders = folders(&root);
    let node = start(&folders);
    let (mut api, _) = node.session("/src/api").await;
    let mut web = node.client().await;
    resume(&mut web, "/src/web", "1").await;
    send(&mut api, "web", "for the first", None).await;
    // Both are of this process, which would get its mailbox back at once.
    let old = std::mem::replace(&mut web, node.client().await);
    assert_eq!(resume(&mut web, "/src/web", "new").await.as_str(), "web-2");
    drop(old);
    until(&mut api, "web", Presence::Away).await;
    assert_eq!(went_to(&node).await, None);
    has_now(&node, "1").await;
    assert_eq!(inbox(&mut web).await.len(), 1);
    assert_eq!(others(&mut web).await, ["api"], "nothing was in the other");
    assert_eq!(went_to(&node).await.as_deref(), Some("web"));
    assert_eq!(went_to(&node).await, None, "once");
    drop((web, api));
    node.stop();

    // It says the name that it was given first, and the conversation too.
    let node = start(&folders);
    let mut web = node.client().await;
    let name = comes_back(&mut web, "/src/web", Some("web-2"), "new").await;
    assert_eq!(name.as_str(), "web");
}

/// Somebody resumes another conversation inside a session. What came for the first one waits for that.
#[tokio::test]
async fn a_session_that_goes_on_with_another_conversation_leaves_its_mailbox_behind() {
    let root = tempfile::tempdir().unwrap();
    let folders = folders(&root);
    let node = start(&folders);
    let mut old = node.client().await;
    assert_eq!(resume(&mut old, "/src/web", "1").await.as_str(), "web");
    let mut web = node.client().await;
    assert_eq!(resume(&mut web, "/src/web", "2").await.as_str(), "web-2");
    drop(old);
    until(&mut web, "web", Presence::Away).await;
    send(&mut web, "web-2", "for the second", None).await;
    has_now(&node, "2").await;
    has_now(&node, "1").await;
    until(&mut web, "web-2", Presence::Away).await;
    assert_eq!(others(&mut web).await, ["web-2"]);
    assert!(inbox(&mut web).await.is_empty());
    assert_eq!(went_to(&node).await.as_deref(), Some("web"));
    drop(web);
    node.stop();

    let node = start(&folders);
    let (mut web, mut two) = (node.client().await, node.client().await);
    let name = comes_back(&mut web, "/src/web", Some("web-2"), "2").await;
    assert_eq!(name.as_str(), "web");
    assert_eq!(resume(&mut two, "/src/web", "2").await.as_str(), "web-2");
    assert_eq!(inbox(&mut two).await.len(), 1);
}

/// Until its hook names the right conversation, somebody may write to it, and it may ask something.
#[tokio::test]
async fn what_a_session_got_and_asked_before_its_hook_spoke_goes_along() {
    let root = tempfile::tempdir().unwrap();
    let node = start(&folders(&root));
    let (mut api, _) = node.session("/src/api").await;
    let mut web = node.client().await;
    resume(&mut web, "/src/web", "1").await;
    has_now(&node, "1").await;
    let old = std::mem::replace(&mut web, node.client().await);
    assert_eq!(resume(&mut web, "/src/web", "new").await.as_str(), "web-2");
    drop(old);
    until(&mut api, "web", Presence::Away).await;
    send(&mut api, "web-2", "in between", None).await;
    let asked = send(&mut web, "api", "a question", None).await;
    has_now(&node, "1").await;
    assert_eq!(others(&mut web).await, ["api"]);
    assert_eq!(inbox(&mut web).await.len(), 1);
    assert_eq!(inbox(&mut api).await.len(), 1);
    send(&mut api, "web-2", "the answer", Some(asked.id)).await;
    assert_eq!(inbox(&mut web).await.len(), 2);
}

/// What its server was started with may be a conversation of somebody else. If the hook knows better, the session
/// is never in that one's mailbox: when it left there, it would take the mail along.
#[tokio::test]
async fn a_session_whose_hook_was_there_first_touches_no_other_mailbox() {
    let root = tempfile::tempdir().unwrap();
    let node = start(&folders(&root));
    let (mut api, _) = node.session("/src/api").await;
    let (mut one, mut two) = (node.client().await, node.client().await);
    assert_eq!(resume(&mut one, "/src/web", "1").await.as_str(), "web");
    assert_eq!(resume(&mut two, "/src/web", "2").await.as_str(), "web-2");
    drop((one, two));
    for name in ["web", "web-2"] {
        until(&mut api, name, Presence::Away).await;
    }
    send(&mut api, "web-2", "for the second", None).await;
    let (mut hook, mut web) = (node.client().await, node.client().await);
    let wait = waits("1");
    let hears = tokio::time::timeout(Duration::from_millis(600), hook.ask(&wait));
    let (heard, name) = tokio::join!(hears, async {
        tokio::time::sleep(Duration::from_millis(200)).await;
        resume(&mut web, "/src/web", "2").await
    });
    assert_eq!(name.as_str(), "web");
    assert!(heard.is_err(), "there is nothing for it: {heard:?}");
    assert!(inbox(&mut web).await.is_empty());
    assert_eq!(others(&mut web).await, ["api", "web-2"]);
}

/// Usually the hook is there first. Then the session is at once where it belongs, and is woken for what waits
/// there. What the hook said counts for later too: somebody may come back with that conversation.
#[tokio::test]
async fn what_a_hook_said_before_its_session_entered_counts() {
    let root = tempfile::tempdir().unwrap();
    let node = start(&folders(&root));
    let (mut api, _) = node.session("/src/api").await;
    let (mut one, mut two) = (node.client().await, node.client().await);
    assert_eq!(resume(&mut one, "/src/web", "1").await.as_str(), "web");
    assert_eq!(resume(&mut two, "/src/web", "2").await.as_str(), "web-2");
    has_now(&node, "2").await;
    drop((one, two));
    for name in ["web", "web-2"] {
        until(&mut api, name, Presence::Away).await;
    }
    send(&mut api, "web", "for the first", None).await;
    let (mut hook, mut web) = (node.client().await, node.client().await);
    let wait = waits("1");
    let (heard, name) = tokio::join!(in_time(hook.ask(&wait)), async {
        tokio::time::sleep(Duration::from_millis(200)).await;
        resume(&mut web, "/src/web", "new").await
    });
    assert_eq!(name.as_str(), "web");
    assert_eq!(heard.unwrap(), mail(&[("api", 1)]));
    assert_eq!(went_to(&node).await, None, "it was never called otherwise");
    assert_eq!(others(&mut web).await, ["api", "web-2"]);

    // Somebody leaves that conversation, for one of another agent program in the same window.
    drop(web);
    until(&mut api, "web", Presence::Away).await;
    let (mut hook, mut web, mut old) = (
        node.client().await,
        node.client().await,
        node.client().await,
    );
    assert_eq!(resume(&mut old, "/src/new", "4").await.as_str(), "new");
    let is_codex = Request::Agent("codex".parse().unwrap());
    old.ask(&is_codex).await.unwrap();
    drop(old);
    until(&mut api, "new", Presence::Away).await;
    let enter = Request::Enter {
        folder: "/src/new".into(),
        before: None,
        conversation: Some("wrong".into()),
        window: None,
        agent: Some("claude".parse().unwrap()),
        shares_parent: false,
        starters: None,
        is_certain: false,
    };
    let wait = waits("3");
    let _ = tokio::join!(
        timeout(Duration::from_millis(500), hook.ask(&wait)),
        async {
            tokio::time::sleep(Duration::from_millis(200)).await;
            let entered = web.ask(&enter).await.unwrap();
            assert_eq!(entered, Reply::Entered("new-2".parse().unwrap()));
        }
    );
    send(&mut api, "new-2", "for the third", None).await;
    has_now(&node, "4").await;
    assert!(inbox(&mut web).await.is_empty());
    let all = others(&mut web).await;
    assert_eq!(all, ["api", "new-2", "web", "web-2"]);
}

/// Another session has the mailbox of the conversation that the hook names.
#[tokio::test]
async fn a_session_keeps_its_mailbox_while_that_of_its_conversation_is_in_use() {
    let root = tempfile::tempdir().unwrap();
    let node = start(&folders(&root));
    let (mut api, _) = node.session("/src/api").await;
    let (mut one, mut two) = (node.client().await, node.client().await);
    assert_eq!(resume(&mut one, "/src/web", "1").await.as_str(), "web");
    assert_eq!(resume(&mut two, "/src/web", "new").await.as_str(), "web-2");
    send(&mut api, "web-2", "for the second", None).await;
    has_now(&node, "1").await;
    assert_eq!(went_to(&node).await, None);
    assert_eq!(inbox(&mut two).await.len(), 1);
    assert!(inbox(&mut one).await.is_empty());
}

/// Its program tells the conversation with each call, and has gone back to an older one. The answer to that
/// call says where it is, so no hook has to.
#[tokio::test]
async fn a_session_says_itself_which_conversation_it_has_now() {
    let root = tempfile::tempdir().unwrap();
    let node = start(&folders(&root));
    let (mut api, _) = node.session("/src/api").await;
    let (mut one, mut web) = (node.client().await, node.client().await);
    assert_eq!(resume(&mut one, "/src/web", "1").await.as_str(), "web");
    assert_eq!(resume(&mut web, "/src/web", "2").await.as_str(), "web-2");
    let says = |conversation: &str| Request::Conversation(conversation.into());
    for conversation in ["2", "2", "3", "2", "", &"x".repeat(101)] {
        assert_eq!(web.ask(&says(conversation)).await.unwrap(), Reply::Noted);
    }
    // In use, so it stays.
    assert_eq!(web.ask(&says("1")).await.unwrap(), Reply::Noted);
    assert_eq!(web.ask(&says("3")).await.unwrap(), Reply::Noted);
    drop(one);
    until(&mut api, "web", Presence::Away).await;
    send(&mut api, "web-2", "for the second", None).await;
    let went = web.ask(&says("1")).await.unwrap();
    assert_eq!(went, Reply::Entered("web".parse().unwrap()));
    assert_eq!(went_to(&node).await, None);
    assert!(inbox(&mut web).await.is_empty());
    let back = web.ask(&says("3")).await.unwrap();
    assert_eq!(back, Reply::Entered("web-2".parse().unwrap()));
    assert_eq!(inbox(&mut web).await.len(), 1);
    let nobody = node.client().await.ask(&says("1")).await;
    assert!(matches!(nobody, Ok(Reply::Failed(_))), "{nobody:?}");
}

/// Some programs run no hook that waits. One at a prompt says it too, before the session has called anything there: so
/// nobody is told of mail for the conversation from before, and the agent hears of the mail for this one.
#[tokio::test]
async fn a_hook_says_at_a_prompt_which_conversation_its_session_has_now() {
    let root = tempfile::tempdir().unwrap();
    let node = start(&folders(&root));
    let (mut api, _) = node.session("/src/api").await;
    let (mut one, mut web) = (node.client().await, node.client().await);
    assert_eq!(resume(&mut one, "/src/web", "1").await.as_str(), "web");
    assert_eq!(resume(&mut web, "/src/web", "2").await.as_str(), "web-2");
    drop(one);
    until(&mut api, "web", Presence::Away).await;
    send(&mut api, "web", "for the first", None).await;
    let mut hook = node.client().await;
    let mut says = async |conversation: &str| {
        let is_in = Request::InConversation {
            session: session(),
            conversation: conversation.into(),
        };
        hook.ask(&is_in).await.unwrap()
    };
    // The one that it has, one without a mailbox, and what is none.
    for conversation in ["2", "3", "2", "", &"x".repeat(101)] {
        assert_eq!(says(conversation).await, Reply::Noted);
        assert_eq!(went_to(&node).await, None);
        assert_eq!(presence(&mut api, "web-2").await, Presence::Running);
    }
    assert_eq!(says("1").await, Reply::Noted);
    assert_eq!(presence(&mut api, "web-2").await, Presence::Away);
    assert_eq!(presence(&mut api, "web").await, Presence::Running);
    assert_eq!(went_to(&node).await.as_deref(), Some("web"));
    assert_eq!(went_to(&node).await, None, "it hears that once");
    send(&mut api, "web-2", "for the second", None).await;
    assert_eq!(inbox(&mut web).await.len(), 1);
    assert_eq!(says("2").await, Reply::Noted);
    assert_eq!(went_to(&node).await.as_deref(), Some("web-2"));
    assert_eq!(inbox(&mut web).await.len(), 1);
}

/// Two sessions go on with the same conversation. Others know each by its name, so it keeps that.
#[tokio::test]
async fn a_second_session_with_the_same_conversation_keeps_its_own_mailbox() {
    let root = tempfile::tempdir().unwrap();
    let node = start(&folders(&root));
    let (mut api, _) = node.session("/src/api").await;
    let (mut one, mut two) = (node.client().await, node.client().await);
    assert_eq!(resume(&mut one, "/src/web", "1").await.as_str(), "web");
    assert_eq!(resume(&mut two, "/src/web", "1").await.as_str(), "web-2");
    // Its MCP server is started again.
    drop(two);
    until(&mut api, "web-2", Presence::Away).await;
    let mut two = node.client().await;
    assert_eq!(resume(&mut two, "/src/web", "1").await.as_str(), "web-2");
    drop(one);
    until(&mut api, "web", Presence::Away).await;
    has_now(&node, "1").await;
    // The hook is gone, and the node hears that a little later.
    until(&mut api, "web-2", Presence::Running).await;
    assert_eq!(presence(&mut api, "web").await, Presence::Away);
}

/// The store of a node that is stopped.
async fn store(folders: &Folders) -> Store {
    let key = store_key(folders, None).unwrap();
    Store::open(&folders.database(), &key).await.unwrap()
}

/// A process that runs here may have the pid and the start time of one from before the computer was started
/// again. Then its mailbox would be in use for ever.
#[tokio::test]
#[cfg(target_os = "linux")]
async fn a_session_from_before_the_system_started_again_has_ended() {
    let this = std::fs::read_to_string("/proc/sys/kernel/random/boot_id").unwrap();
    let root = tempfile::tempdir().unwrap();
    let folders = folders(&root);
    let node = start(&folders);
    drop(node.session("/src/web").await);
    node.stop();

    // As an older bark wrote it, which did not say which start it was. This is a process that runs, and
    // not the one of the clients here.
    let own = this_test();
    let older = format!(r#"{{"pid":{},"started":{}}}"#, own.pid, own.started);
    let with = |process: String| {
        let folders = folders.clone();
        async move {
            let mut store = store(&folders).await;
            let before = "web".parse().unwrap();
            let comer = Comer {
                before: Some(&before),
                process: Some(&process),
                ..Comer::default()
            };
            let folder = Path::new("/src/web");
            store.enter_as(folder, &comer).await.unwrap();
            store.close().await.unwrap();
        }
    };
    with(older).await;
    let node = start(&folders);
    let (mut web, name) = node.session("/src/web").await;
    assert_eq!(name.as_str(), "web-2", "the other one runs");
    let takes = Request::Rename("web".parse().unwrap());
    let taken = web.ask(&takes).await.unwrap();
    assert_eq!(taken, Reply::Renamed(Renamed::Taken));
    drop(web);
    node.stop();

    let holder = Holder {
        session: own,
        server: None,
        parent: None,
    };
    let earlier = holder
        .stored()
        .replace(this.trim(), "4f6147ba-6f13-414e-a419");
    with(earlier).await;
    let node = start(&folders);
    let (mut web, _) = node.session("/src/web").await;
    let taken = web.ask(&takes).await.unwrap();
    assert_eq!(taken, Reply::Renamed(Renamed::Done));
    drop(web);
    node.stop();
    // Whoever enters says it from then on.
    let web = "web".parse().unwrap();
    let its = store(&folders).await.process_of(&web).await.unwrap();
    assert!(its.unwrap().contains(this.trim()));
}

#[tokio::test]
async fn what_is_no_conversation_is_not_kept() {
    for (what, is_kept) in [
        (String::new(), false),
        ("x".into(), true),
        ("x".repeat(100), true),
        ("x".repeat(101), false),
    ] {
        let root = tempfile::tempdir().unwrap();
        let folders = folders(&root);
        let node = start(&folders);
        let (mut one, mut two) = (node.client().await, node.client().await);
        resume(&mut one, "/src/web", "1").await;
        assert_eq!(resume(&mut two, "/src/web", &what).await.as_str(), "web-2");
        let Reply::Status(status) = one.ask(&Request::Status).await.unwrap() else {
            panic!("no status");
        };
        let mut mailboxes = status.mailboxes.iter();
        let (its, _) = mailboxes
            .find(|(its, _)| its.name.as_str() == "web-2")
            .unwrap();
        let expected = is_kept.then_some(what.as_str());
        assert_eq!(
            its.conversation.as_deref(),
            expected,
            "{} bytes",
            what.len()
        );
    }
}

#[tokio::test]
async fn if_the_name_it_had_is_taken_the_conversation_counts() {
    let root = tempfile::tempdir().unwrap();
    let folders = folders(&root);
    let node = start(&folders);
    let mut clients = [
        node.client().await,
        node.client().await,
        node.client().await,
    ];
    for (client, conversation) in clients.iter_mut().zip(["1", "2", "3"]) {
        resume(client, "/src/web", conversation).await;
    }
    drop(clients);
    node.stop();
    let node = start(&folders);
    let mut clients = [node.client().await, node.client().await];
    let sessions = [("1", "web"), ("3", "web-3")];
    for (client, (conversation, expected)) in clients.iter_mut().zip(sessions) {
        let request = Request::Enter {
            folder: "/src/web".into(),
            before: Some("web".parse().unwrap()),
            conversation: Some(conversation.into()),
            window: None,
            agent: None,
            shares_parent: false,
            starters: None,
            is_certain: false,
        };
        let entered = client.ask(&request).await.unwrap();
        assert_eq!(entered, Reply::Entered(expected.parse().unwrap()));
    }
}

/// Only its hooks know the new one: an MCP server keeps what it was started with.
#[tokio::test]
async fn a_hook_tells_which_conversation_its_session_has_now() {
    let root = tempfile::tempdir().unwrap();
    let folders = folders(&root);
    let node = start(&folders);
    let mut other = node.client().await;
    let mut web = node.client().await;
    assert_eq!(resume(&mut other, "/src/web", "1").await.as_str(), "web");
    // Its connection is the newest of this process, so the hook is its own.
    assert_eq!(resume(&mut web, "/src/web", "2").await.as_str(), "web-2");
    let mut hook = node.client().await;
    let request = Request::Wait {
        session: session(),
        conversation: Some("cleared".into()),
        says_heard: false,
    };
    let nothing = tokio::time::timeout(Duration::from_millis(200), hook.ask(&request)).await;
    assert!(nothing.is_err(), "{nothing:?}");
    drop((other, web, hook));
    node.stop();

    let node = start(&folders);
    let mut web = node.client().await;
    let back = resume(&mut web, "/src/web", "cleared").await;
    assert_eq!(back.as_str(), "web-2");
}

/// The node was started again after a `/clear`. The MCP server still says what it was started with.
#[tokio::test]
async fn a_session_that_comes_back_by_name_keeps_the_newer_conversation() {
    let root = tempfile::tempdir().unwrap();
    let folders = folders(&root);
    let node = start(&folders);
    let (mut other, mut web) = (node.client().await, node.client().await);
    resume(&mut other, "/src/web", "1").await;
    assert_eq!(resume(&mut web, "/src/web", "2").await.as_str(), "web-2");
    let mut hook = node.client().await;
    let wait = Request::Wait {
        session: session(),
        conversation: Some("cleared".into()),
        says_heard: false,
    };
    let nothing = tokio::time::timeout(Duration::from_millis(200), hook.ask(&wait)).await;
    assert!(nothing.is_err(), "{nothing:?}");
    drop((other, web, hook));
    node.stop();

    let node = start(&folders);
    let mut web = node.client().await;
    let name = comes_back(&mut web, "/src/web", Some("web-2"), "2").await;
    assert_eq!(name.as_str(), "web-2");
    drop(web);
    node.stop();

    let node = start(&folders);
    let mut web = node.client().await;
    let back = resume(&mut web, "/src/web", "cleared").await;
    assert_eq!(back.as_str(), "web-2");
}

/// It is back in the mailbox of the conversation that its hook named last, and its server still says the first one.
/// When the hook names that one again, it goes there.
#[tokio::test]
async fn a_session_that_is_back_goes_to_its_first_conversation_when_its_hook_names_that() {
    let root = tempfile::tempdir().unwrap();
    let folders = folders(&root);
    let node = start(&folders);
    let mut old = node.client().await;
    assert_eq!(resume(&mut old, "/src/web", "1").await.as_str(), "web");
    let mut web = node.client().await;
    assert_eq!(resume(&mut web, "/src/web", "2").await.as_str(), "web-2");
    drop(old);
    until(&mut web, "web", Presence::Away).await;
    has_now(&node, "2").await;
    has_now(&node, "1").await;
    drop(web);
    node.stop();

    let node = start(&folders);
    let mut web = node.client().await;
    let back = comes_back(&mut web, "/src/web", Some("web"), "2").await;
    assert_eq!(back.as_str(), "web");
    assert_eq!(others(&mut web).await, ["web-2"]);
    has_now(&node, "2").await;
    assert_eq!(others(&mut web).await, ["web"]);
}

/// It asks the node this, prints the answer and ends, while its connection stays open for as long as the node runs.
#[test]
#[ignore = "a program for the tests below"]
#[expect(
    clippy::zombie_processes,
    reason = "the other process has to outlive this one"
)]
fn program_that_ends_before_its_connection() {
    let of_test = |name| std::env::var(name).expect("only the tests below start this");
    let mut stream = std::os::unix::net::UnixStream::connect(of_test(SOCKET)).unwrap();
    writeln!(stream, "{}", of_test(REQUEST)).unwrap();
    let mut answer = String::new();
    let mut lines = BufReader::new(stream.try_clone().unwrap());
    lines.read_line(&mut answer).unwrap();
    println!("\nanswer {answer}");
    let mut other = Command::new("cat");
    other.stdin(Stdio::from(OwnedFd::from(stream)));
    let other = other.stdout(Stdio::null()).stderr(Stdio::null());
    other.spawn().unwrap();
}

const SOCKET: &str = "BARK_TEST_SOCKET";
const REQUEST: &str = "BARK_TEST_REQUEST";

/// What the node answers a program that this process starts. The program has ended then, but its connection has not.
fn answers_one_that_ends(node: &Running, request: &Request) -> Reply {
    let mut program = this_program("program_that_ends_before_its_connection");
    program
        .env(SOCKET, node.folders.socket())
        .env(REQUEST, serde_json::to_string(request).unwrap());
    let output = String::from_utf8(program.output().unwrap().stdout).unwrap();
    let answer = output.lines().find_map(|line| line.strip_prefix("answer "));
    serde_json::from_str(answer.unwrap_or_else(|| panic!("{output}"))).unwrap()
}

#[test]
#[ignore = "a program for the test below"]
#[expect(
    clippy::zombie_processes,
    reason = "the other process has to outlive this one"
)]
fn program_that_has_ended_when_the_node_hears_of_it() {
    let of_test = |name| std::env::var(name).expect("only the test below starts this");
    let stream = std::os::unix::net::UnixStream::connect(of_test(SOCKET)).unwrap();
    let asks = r#"while kill -0 "$1"; do sleep 0.01; done; echo "$2"; read -r answer; echo "$answer" > "$3"; cat"#;
    let mut other = Command::new("sh");
    other
        .args(["-c", asks, "sh", &std::process::id().to_string()])
        .args([of_test(REQUEST), of_test(ANSWER)]);
    other.stdin(Stdio::from(OwnedFd::from(stream.try_clone().unwrap())));
    let other = other.stdout(Stdio::from(OwnedFd::from(stream)));
    other.stderr(Stdio::null()).spawn().unwrap();
}

const ANSWER: &str = "BARK_TEST_ANSWER";

/// The node was busy or stopped meanwhile. A mailbox would be in use until this connection ends, and the next session of the
/// conversation would get another one.
#[tokio::test]
async fn a_program_that_has_ended_before_the_node_hears_of_it_gets_no_mailbox() {
    let root = tempfile::tempdir().unwrap();
    let node = start(&folders(&root));
    let answer = root.path().join("answer");
    let request = enter_for("/src/web", None, "1", false);
    let mut program = this_program("program_that_has_ended_when_the_node_hears_of_it");
    program
        .env(SOCKET, node.folders.socket())
        .env(REQUEST, serde_json::to_string(&request).unwrap())
        .env(ANSWER, &answer);
    assert!(program.output().unwrap().status.success());
    let said = poll_for("the answer", || {
        let said = std::fs::read_to_string(&answer).ok()?;
        said.ends_with('\n').then_some(said)
    });
    let said: Reply = serde_json::from_str(&said).unwrap();
    assert_eq!(
        said,
        Reply::Failed("the program that asks has ended".into())
    );
    let mut next = node.client().await;
    assert_eq!(resume(&mut next, "/src/web", "1").await.as_str(), "web");
}

/// The window of a server that has ended.
#[derive(Clone, Copy, PartialEq)]
enum Window {
    Closed,
    /// It is the process of the test, and runs on.
    This,
}

/// A server with this conversation was in this mailbox and has ended.
fn server_has_ended(node: &Running, window: Window, conversation: &str, mailbox: &str) {
    let enter = Request::Enter {
        folder: "/src/web".into(),
        before: None,
        conversation: Some(conversation.into()),
        window: None,
        agent: None,
        shares_parent: window == Window::Closed,
        starters: None,
        is_certain: false,
    };
    let entered = Reply::Entered(mailbox.parse().unwrap());
    assert_eq!(answers_one_that_ends(node, &enter), entered);
}

/// An agent program starts the next server when the old one has ended. The node may hear of the new one first,
/// because it still had something to do for the old one.
#[tokio::test]
async fn a_server_gets_the_mailbox_of_one_that_has_ended_also_before_its_connection_has() {
    let root = tempfile::tempdir().unwrap();
    let node = start(&folders(&root));
    let (mut api, _) = node.session("/src/api").await;
    for _ in 0..3 {
        server_has_ended(&node, Window::This, "1", "web");
        assert_eq!(others(&mut api).await, ["web"]);
    }
}

/// Somebody closes a window, and goes on with its conversation in another one that is there already. The node may hear that
/// before it hears of the end. The session says it only once, so it would stay where it is.
#[tokio::test]
async fn a_session_goes_to_the_mailbox_of_a_window_that_has_closed_also_before_its_connection_has()
{
    let root = tempfile::tempdir().unwrap();
    let node = start(&folders(&root));
    let (mut api, _) = node.session("/src/api").await;
    let mut web = node.client().await;
    assert_eq!(resume(&mut web, "/src/web", "2").await.as_str(), "web");
    server_has_ended(&node, Window::Closed, "1", "web-2");
    send(&mut api, "web-2", "for the first", None).await;
    let went = web.ask(&Request::Conversation("1".into())).await.unwrap();
    assert_eq!(went, Reply::Entered("web-2".parse().unwrap()));
    assert_eq!(texts(&inbox(&mut web).await), ["for the first"]);
}

/// The same when a hook says it.
#[tokio::test]
async fn a_hook_moves_its_session_there_too() {
    let root = tempfile::tempdir().unwrap();
    let node = start(&folders(&root));
    let (mut api, _) = node.session("/src/api").await;
    let mut web = node.client().await;
    assert_eq!(resume(&mut web, "/src/web", "2").await.as_str(), "web");
    server_has_ended(&node, Window::Closed, "1", "web-2");
    send(&mut api, "web-2", "for the first", None).await;
    has_now(&node, "1").await;
    assert_eq!(texts(&inbox(&mut web).await), ["for the first"]);
}

/// The hook of a window says it when the server of that window has just ended itself. The next server there goes on in the
/// mailbox of the conversation.
#[tokio::test]
async fn a_window_whose_own_server_has_ended_gets_the_mailbox_that_its_hook_named() {
    let root = tempfile::tempdir().unwrap();
    let node = start(&folders(&root));
    let (mut api, _) = node.session("/src/api").await;
    server_has_ended(&node, Window::Closed, "2", "web");
    send(&mut api, "web", "for the second", None).await;
    server_has_ended(&node, Window::This, "1", "web-2");
    for conversation in ["1", "2"] {
        let is_in = Request::InConversation {
            session: std::process::id().cast_signed(),
            conversation: conversation.into(),
        };
        assert_eq!(answers_one_that_ends(&node, &is_in), Reply::Noted);
    }
    server_has_ended(&node, Window::This, "2", "web");
}

#[tokio::test]
async fn the_name_of_a_window_that_has_closed_can_be_taken_also_before_its_connection_has() {
    let root = tempfile::tempdir().unwrap();
    let node = start(&folders(&root));
    let mut web = node.client().await;
    assert_eq!(resume(&mut web, "/src/web", "2").await.as_str(), "web");
    server_has_ended(&node, Window::Closed, "1", "web-2");
    let takes = Request::Rename("web-2".parse().unwrap());
    let taken = web.ask(&takes).await.unwrap();
    assert_eq!(taken, Reply::Renamed(Renamed::Done));
}

/// In the place of an older node, for one connection. It refuses what this one knows no answer to. All that it was asked.
fn older_node(
    folders: &Folders,
    answer: impl Fn(&str) -> Option<Reply> + Send + 'static,
) -> tokio::task::JoinHandle<Vec<String>> {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    // It makes the folder.
    start(folders).stop();
    let socket = folders.socket();
    let _ = std::fs::remove_file(&socket);
    let listener = tokio::net::UnixListener::bind(&socket).unwrap();
    tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let (read, mut write) = stream.into_split();
        let mut lines = BufReader::new(read).lines();
        let mut asked = Vec::new();
        while let Some(line) = lines.next_line().await.unwrap() {
            let refusal = "not a request that this version of bark knows";
            let reply = answer(&line).unwrap_or_else(|| Reply::Failed(refusal.into()));
            asked.push(line);
            let reply = serde_json::to_string(&reply).unwrap() + "\n";
            write.write_all(reply.as_bytes()).await.unwrap();
        }
        asked
    })
}

fn requests(lines: &[String]) -> Vec<Request> {
    let lines = lines.iter();
    lines
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

/// It refuses a request with a field that it does not know, and it may run on after an update.
#[tokio::test]
async fn an_older_node_is_asked_again_without_the_conversation() {
    let root = tempfile::tempdir().unwrap();
    let folders = folders(&root);
    let older = older_node(&folders, |line| {
        (!line.contains("conversation")).then(|| Reply::Entered("web".parse().unwrap()))
    });
    let mut client = Client::connect(&folders).await.unwrap();
    assert_eq!(resume(&mut client, "/src/web", "1").await.as_str(), "web");
    assert_eq!(enter(&mut client, "/src/web", None).await.as_str(), "web");
    drop(client);
    // Three times for the first one: as it is, without what started it, and without the conversation.
    let asked = older.await.unwrap();
    assert_eq!(asked.len(), 4, "without one it is asked once: {asked:?}");
}

/// What a mailbox says about the agent program of its last session, by name.
async fn agents(node: &Running) -> Vec<(String, Option<String>)> {
    let mut client = node.client().await;
    let Reply::Status(status) = client.ask(&Request::Status).await.unwrap() else {
        panic!("no status");
    };
    let agent = |(load, _): (Load, _)| (load.name.to_string(), load.agent.map(|it| it.to_string()));
    status.mailboxes.into_iter().map(agent).collect()
}

async fn enter_as(client: &mut Client, folder: &str, before: Option<&str>, agent: Option<&str>) {
    let request = Request::Enter {
        folder: folder.into(),
        before: before.map(|it| it.parse().unwrap()),
        conversation: None,
        window: None,
        agent: agent.map(|it| it.parse().unwrap()),
        shares_parent: false,
        starters: None,
        is_certain: false,
    };
    let entered = client.ask(&request).await.unwrap();
    assert!(matches!(entered, Reply::Entered(_)), "{entered:?}");
}

/// A session says which agent program it is when it enters. Its mailbox keeps that while it has no session
/// and over a start of the node, and the next session's word counts, also if that says nothing.
#[tokio::test]
async fn a_mailbox_has_the_agent_program_of_its_last_session() {
    let root = tempfile::tempdir().unwrap();
    let folders = folders(&root);
    let node = start(&folders);
    let (mut web, mut api) = (node.client().await, node.client().await);
    enter_as(&mut web, "/src/web", None, Some("codex")).await;
    enter_as(&mut api, "/src/api", None, None).await;
    let both = [("api".into(), None), ("web".into(), Some("codex".into()))];
    assert_eq!(agents(&node).await, both);
    drop((web, api));
    node.stop();
    let node = start(&folders);
    assert_eq!(agents(&node).await, both);
    let mut api = node.client().await;
    enter_as(&mut api, "/src/api", Some("api"), None).await;
    for (says, has) in [(Some("claude"), Some("claude")), (None, None)] {
        let mut web = node.client().await;
        enter_as(&mut web, "/src/web", Some("web"), says).await;
        let agents = agents(&node).await;
        assert_eq!(agents[1], ("web".into(), has.map(str::to_owned)));
        // The next one gets its mailbox only when the node knows that this one is gone.
        drop(web);
        until(&mut api, "web", Presence::Away).await;
    }
}

/// A session has its mailbox before it knows which agent program it is, so that it can be reached at once.
/// When it knows, it says so over the same connection. That is no step, and it does not need the name
/// that the mailbox had when the session entered.
#[tokio::test]
async fn a_session_says_which_agent_program_it_is_after_it_entered() {
    let root = tempfile::tempdir().unwrap();
    let folders = folders(&root);
    let node = start(&folders);
    let (mut web, mut api, mut asks) = (
        node.client().await,
        node.client().await,
        node.client().await,
    );
    let says = |agent: &str| Request::Agent(agent.parse().unwrap());
    // Without a mailbox there is nothing to say it for.
    let early = web.ask(&says("codex")).await.unwrap();
    assert_eq!(early, Reply::Failed("enter a mailbox first".into()));
    enter_as(&mut web, "/src/web", None, None).await;
    enter_as(&mut api, "/src/api", None, Some("claude")).await;
    let none = [("api".into(), Some("claude".into())), ("web".into(), None)];
    assert_eq!(agents(&node).await, none);
    let step = asks.ask(&Request::LastStep).await.unwrap();

    assert_eq!(web.ask(&says("codex")).await.unwrap(), Reply::Noted);
    let both = [
        ("api".into(), Some("claude".into())),
        ("web".into(), Some("codex".into())),
    ];
    assert_eq!(agents(&node).await, both);
    assert_eq!(asks.ask(&Request::LastStep).await.unwrap(), step);
    // The connection goes on as before.
    assert!(matches!(
        web.ask(&Request::Who).await.unwrap(),
        Reply::Who { .. }
    ));

    // The mailbox got another name meanwhile.
    let renamed = web.ask(&Request::Rename("shop".parse().unwrap())).await;
    assert_eq!(renamed.unwrap(), Reply::Renamed(Renamed::Done));
    assert_eq!(web.ask(&says("agy")).await.unwrap(), Reply::Noted);
    let renamed = [
        ("api".into(), Some("claude".into())),
        ("shop".into(), Some("agy".into())),
    ];
    assert_eq!(agents(&node).await, renamed);
    // It stays over a start of the node, and until the next session of that mailbox enters.
    drop((web, api, asks));
    node.stop();
    let node = start(&folders);
    assert_eq!(agents(&node).await, renamed);
    let mut again = node.client().await;
    enter_as(&mut again, "/src/web", Some("shop"), None).await;
    assert_eq!(agents(&node).await[1], ("shop".into(), None));
}

/// The session of an older bark: `Enter` as 0.2.0 wrote it, without the newer fields. It gets a mailbox, and
/// the mailbox has no agent.
#[tokio::test]
async fn a_session_of_an_older_bark_enters_and_has_no_agent() {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    let root = tempfile::tempdir().unwrap();
    let folders = folders(&root);
    let node = start(&folders);
    let mut newer = node.client().await;
    enter_as(&mut newer, "/src/web", None, Some("codex")).await;
    let (mut db, _) = node.session("/src/db").await;
    drop(newer);
    until(&mut db, "web", Presence::Away).await;
    for (line, name) in [
        (
            r#"{"enter":{"folder":{"Unix":[47,115,114,99,47,119,101,98]},"before":"web"}}"#,
            "web",
        ),
        (
            r#"{"enter":{"folder":{"Unix":[47,115,114,99,47,97,112,105]},"before":null,"conversation":"c1"}}"#,
            "api",
        ),
    ] {
        let stream = tokio::net::UnixStream::connect(folders.socket())
            .await
            .unwrap();
        let (read, mut write) = stream.into_split();
        write
            .write_all(format!("{line}\n").as_bytes())
            .await
            .unwrap();
        let answer = BufReader::new(read).lines().next_line().await.unwrap();
        assert_eq!(answer.unwrap(), format!(r#"{{"entered":"{name}"}}"#));
    }
    // What it had from a newer session before is gone: its last session did not say.
    assert_eq!(
        agents(&node).await,
        [
            ("api".into(), None),
            ("db".into(), None),
            ("web".into(), None)
        ]
    );
}

/// A later bark may ask what this node does not know, as this bark asks a node of 0.2.0 which agent
/// program a session is. The node says that it does not know the request, and reads on: the session
/// keeps its mailbox and its connection.
#[tokio::test]
async fn a_request_that_the_node_does_not_know_ends_no_connection() {
    use tokio::io::{AsyncBufReadExt, BufReader};
    let root = tempfile::tempdir().unwrap();
    let folders = folders(&root);
    let node = start(&folders);
    let stream = tokio::net::UnixStream::connect(folders.socket())
        .await
        .unwrap();
    let (read, mut write) = stream.into_split();
    let mut answers = BufReader::new(read).lines();
    let unknown = r#"{"failed":"not a request that this version of bark knows"#;
    for (line, answer) in [
        (r#"{"zebra":"codex"}"#, unknown),
        (
            r#"{"enter":{"folder":{"Unix":[47,115,114,99,47,119,101,98]},"before":null}}"#,
            r#"{"entered":"web"}"#,
        ),
        (r#"{"zebra":"codex"}"#, unknown),
        (r#""zebra""#, unknown),
        (r#"{"agent":"Zed 9"}"#, unknown),
        (r#"{"agent":"codex","since":9}"#, unknown),
        (r#""who""#, r#"{"who":{"name":"web","others":[]}}"#),
        (r#"{"agent":"codex"}"#, r#""noted""#),
    ] {
        write
            .write_all(format!("{line}\n").as_bytes())
            .await
            .unwrap();
        let said = answers.next_line().await.unwrap().unwrap();
        assert!(said.starts_with(answer), "{line}: {said}");
    }
    assert_eq!(agents(&node).await, [("web".into(), Some("codex".into()))]);
}

/// `Enter` as the node of 0.2.0 read it: it refuses each field that it does not know.
#[derive(serde::Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
enum EnterOf020 {
    #[allow(dead_code)]
    Enter {
        folder: std::ffi::OsString,
        before: Option<SessionName>,
        #[serde(default)]
        conversation: Option<String>,
    },
}

/// A newer session with a node of 0.2.0, which may run on after an update. It is asked again with one part
/// less each time, the newest first, until it knows all of it.
#[tokio::test]
async fn a_node_of_an_older_bark_is_asked_again_without_the_agent() {
    let root = tempfile::tempdir().unwrap();
    let folders = folders(&root);
    let older = older_node(&folders, |line| {
        let known = serde_json::from_str::<EnterOf020>(line).ok();
        known.map(|_| Reply::Entered("web".parse().unwrap()))
    });
    let enter = |window: Option<Process>, agent: Option<&str>| Request::Enter {
        folder: "/src/web".into(),
        before: None,
        conversation: Some("one".into()),
        window,
        agent: agent.map(|it| it.parse().unwrap()),
        shares_parent: false,
        starters: None,
        is_certain: false,
    };
    let window = Process {
        pid: 42,
        started: 7,
    };
    let mut client = Client::connect(&folders).await.unwrap();
    let entered = client.ask(&enter(Some(window), Some("codex"))).await;
    assert_eq!(entered.unwrap(), Reply::Entered("web".parse().unwrap()));
    drop(client);
    let asked = [
        enter(Some(window), Some("codex")),
        enter(Some(window), None),
        enter(None, None),
    ];
    assert_eq!(requests(&older.await.unwrap()), asked);
}

/// Such as a window of pi with an extension that opens a session of its own there.
#[tokio::test]
async fn of_two_sessions_in_one_process_each_hears_at_a_prompt_of_its_own_mail() {
    let root = tempfile::tempdir().unwrap();
    let node = start(&folders(&root));
    let (mut api, _) = node.session("/src/api").await;
    let (mut one, mut two) = (node.client().await, node.client().await);
    resume(&mut one, "/src/web", "1").await;
    assert_eq!(resume(&mut two, "/src/web", "2").await.as_str(), "web-2");
    let nothing = mail(&[]);
    send(&mut api, "web", "for the first", None).await;
    for _ in 0..2 {
        assert_eq!(at_prompt_of(&node, "2").await, nothing);
        assert_eq!(at_prompt_of(&node, "1").await, mail(&[("api", 1)]));
    }
    send(&mut api, "web-2", "for the second", None).await;
    send(&mut api, "web-2", "for the second", None).await;
    assert_eq!(at_prompt_of(&node, "1").await, mail(&[("api", 1)]));
    assert_eq!(at_prompt_of(&node, "2").await, mail(&[("api", 2)]));
    // A hook that names none is from the newest one.
    assert_eq!(at_prompt(&node).await, mail(&[("api", 2)]));
    // A third one has no server of bark. It takes nothing from the others that they hear only once, or not for ten minutes.
    inbox(&mut one).await;
    assert_eq!(at_prompt_of(&node, "3").await, nothing);
    assert_eq!(at_prompt_of(&node, "2").await, mail(&[("api", 2)]));
    assert_eq!(at_prompt_of(&node, "1").await, listed_before(1));
    assert_eq!(at_prompt_of(&node, "1").await, nothing);
}

/// The hook of a session, which says which conversation that has, waits. Nothing has come for it so far.
async fn still_waits(node: &Running, conversation: &str) -> tokio::task::JoinHandle<Reply> {
    let mut hook = node.client().await;
    let waits = waits(conversation);
    let hook = tokio::spawn(async move { hook.ask(&waits).await.unwrap() });
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(!hook.is_finished(), "{:?}", hook.await);
    hook
}

/// Each time would be a turn on somebody's account, and the agent would find nothing.
#[tokio::test]
async fn no_mail_of_another_session_in_the_process_wakes_one() {
    // The first one waits when both are there, or before the second one comes, or before it is there itself.
    for before in ["none", "2", "1"] {
        let root = tempfile::tempdir().unwrap();
        let node = start(&folders(&root));
        let (mut api, _) = node.session("/src/api").await;
        let (mut one, mut two) = (node.client().await, node.client().await);
        let mut hook = None;
        if before == "1" {
            hook = Some(still_waits(&node, "1").await);
        }
        assert_eq!(resume(&mut one, "/src/web", "1").await.as_str(), "web");
        if before == "2" {
            hook = Some(still_waits(&node, "1").await);
        }
        let name = resume(&mut two, "/src/web", "2").await;
        assert_eq!(name.as_str(), "web-2", "{before}");
        let hook = match hook {
            Some(hook) => hook,
            None => still_waits(&node, "1").await,
        };
        until(&mut api, "web", Presence::Listening).await;
        until(&mut api, "web-2", Presence::Running).await;
        send(&mut api, "web-2", "for the second", None).await;
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert!(!hook.is_finished(), "{before}: {:?}", hook.await);
        send(&mut api, "web", "for the first", None).await;
        send(&mut api, "web", "for the first", None).await;
        let heard = in_time(hook).await.unwrap();
        assert!(
            matches!(&heard, Reply::Unread(its) if its.from.len() == 1),
            "{heard:?}"
        );
        assert_eq!(at_prompt_of(&node, "1").await, mail(&[("api", 2)]));
        assert_eq!(at_prompt_of(&node, "2").await, mail(&[("api", 1)]));
    }
}

/// Its server was started for this conversation and no other, as an extension of an agent program has it done.
async fn stands_for(
    client: &mut Client,
    folder: &str,
    before: Option<&str>,
    conversation: &str,
) -> SessionName {
    let mut enter = enter_for(folder, before, conversation, false);
    let Request::Enter { is_certain, .. } = &mut enter else {
        panic!("{enter:?}");
    };
    *is_certain = true;
    match client.ask(&enter).await.unwrap() {
        Reply::Entered(name) => name,
        other => panic!("{other:?}"),
    }
}

/// Each hears of its own mail and has it, and the hook of the first one has only waited for that.
async fn are_apart(
    node: &Running,
    [(one, mut in_one), (two, mut in_two)]: [(&str, Client); 2],
    hook: tokio::task::JoinHandle<Reply>,
    case: &str,
) {
    let [name_of_one, name_of_two] = [&mut in_one, &mut in_two].map(|client| async {
        match client.ask(&Request::Who).await.unwrap() {
            Reply::Who { name, .. } => name.to_string(),
            other => panic!("{other:?}"),
        }
    });
    let (name_of_one, name_of_two) = (name_of_one.await, name_of_two.await);
    let (mut db, _) = node.session("/src/db").await;
    send(&mut db, &name_of_two, "for the second", None).await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(!hook.is_finished(), "{case}: {:?}", hook.await);
    send(&mut db, &name_of_one, "for the first", None).await;
    let heard = in_time(hook).await.unwrap();
    assert!(matches!(heard, Reply::Unread(_)), "{case}: {heard:?}");
    let all = [
        (one, in_one, "for the first"),
        (two, in_two, "for the second"),
    ];
    for (conversation, mut client, text) in all {
        let said = at_prompt_of(node, conversation).await;
        assert_eq!(said, mail(&[("db", 1)]), "{case}: {conversation}");
        assert_eq!(texts(&inbox(&mut client).await), [text], "{case}");
    }
}

/// The hook may be there before the server of its session, and then that of another one enters. Each has the mailbox that it had.
#[tokio::test]
async fn a_hook_that_is_there_before_its_session_moves_no_other_one() {
    for order in ["hook 2 1", "2 hook 1", "1 hook 2", "hook 1 2"] {
        for is_after_a_restart in [false, true] {
            let case = format!("{order}, after a restart: {is_after_a_restart}");
            let root = tempfile::tempdir().unwrap();
            let folders = folders(&root);
            let mut node = start(&folders);
            if is_after_a_restart {
                let (mut one, mut two) = (node.client().await, node.client().await);
                stands_for(&mut one, "/src/web", None, "1").await;
                stands_for(&mut two, "/src/web", None, "2").await;
                node.stop();
                drop((one, two));
                node = start(&folders);
            }
            let before = |name| is_after_a_restart.then_some(name);
            let (mut one, mut two) = (node.client().await, node.client().await);
            let (mut hook, mut names) = (None, Vec::new());
            for step in order.split(' ') {
                match step {
                    "1" => names.push(stands_for(&mut one, "/src/web", before("web"), "1").await),
                    "2" => names.push(stands_for(&mut two, "/src/web", before("web-2"), "2").await),
                    _ => hook = Some(still_waits(&node, "1").await),
                }
            }
            let first = match is_after_a_restart && order.find('2') < order.find('1') {
                true => ["web-2", "web"],
                false => ["web", "web-2"],
            };
            let names: Vec<_> = names.iter().map(SessionName::as_str).collect();
            assert_eq!(names, first, "{case}");
            are_apart(&node, [("1", one), ("2", two)], hook.unwrap(), &case).await;
        }
    }
}

/// The server of the window ends, and the next one is slow to start. Its hook is there first, with the same conversation as after
/// a `/reload`, or a new one as after a `/new`.
#[tokio::test]
async fn a_hook_waits_for_the_next_server_of_its_session() {
    for next in ["1", "3"] {
        let root = tempfile::tempdir().unwrap();
        let node = start(&folders(&root));
        let (mut one, mut two) = (node.client().await, node.client().await);
        stands_for(&mut one, "/src/web", None, "1").await;
        assert_eq!(
            stands_for(&mut two, "/src/web", None, "2").await.as_str(),
            "web-2"
        );
        drop(one);
        let (mut api, _) = node.session("/src/api").await;
        until(&mut api, "web", Presence::Away).await;
        let hook = still_waits(&node, next).await;
        // What does not wait says it too.
        let is_in = Request::InConversation {
            session: session(),
            conversation: next.into(),
        };
        let mut other = node.client().await;
        assert_eq!(other.ask(&is_in).await.unwrap(), Reply::Noted);
        let mut one = node.client().await;
        let name = stands_for(&mut one, "/src/web", None, next).await;
        assert_eq!(name.as_str(), "web", "the window keeps it");
        are_apart(&node, [(next, one), ("2", two)], hook, next).await;
    }
}

/// A `/reload` ends the servers of both, and the next ones come in any order, with a hook before them or without one.
#[tokio::test]
async fn two_sessions_of_a_process_come_back_to_their_mailboxes_in_any_order() {
    for order in ["hook 2 1", "2 hook 1", "1 hook 2", "hook 1 2", "2 1 hook"] {
        let root = tempfile::tempdir().unwrap();
        let node = start(&folders(&root));
        let (mut one, mut two) = (node.client().await, node.client().await);
        stands_for(&mut one, "/src/web", None, "1").await;
        stands_for(&mut two, "/src/web", None, "2").await;
        // A hook has confirmed what the first one said.
        has_now(&node, "1").await;
        drop((one, two));
        let (mut api, _) = node.session("/src/api").await;
        until(&mut api, "web", Presence::Away).await;
        until(&mut api, "web-2", Presence::Away).await;
        let (mut one, mut two) = (node.client().await, node.client().await);
        let mut hook = None;
        for step in order.split(' ') {
            match step {
                "1" => {
                    let name = stands_for(&mut one, "/src/web", None, "1").await;
                    assert_eq!(name.as_str(), "web", "{order}");
                }
                "2" => {
                    let name = stands_for(&mut two, "/src/web", None, "2").await;
                    assert_eq!(name.as_str(), "web-2", "{order}");
                }
                _ => hook = Some(still_waits(&node, "1").await),
            }
        }
        are_apart(&node, [("1", one), ("2", two)], hook.unwrap(), order).await;
    }
}

/// Its user goes on with a session of another window, which has closed. No hook has to say so: waking may be turned off.
#[tokio::test]
async fn a_session_has_the_mailbox_of_the_conversation_that_it_stands_for_at_once() {
    let root = tempfile::tempdir().unwrap();
    let node = start(&folders(&root));
    let (mut api, _) = node.session("/src/api").await;
    let mut closed = programs(&node, SESSION);
    let enter = enter_for("/src/web", None, "9", false);
    assert_eq!(closed.enters(&enter), "web");
    let (mut one, mut two) = (node.client().await, node.client().await);
    let name = stands_for(&mut one, "/src/web", None, "1").await;
    assert_eq!(name.as_str(), "web-2");
    // Its window was in another one, and a hook has said so.
    has_now(&node, "1").await;
    let name = stands_for(&mut two, "/src/web", None, "2").await;
    assert_eq!(name.as_str(), "web-3");
    closed.kill(closed.session());
    drop((closed, one));
    until(&mut api, "web-2", Presence::Away).await;
    let mut one = node.client().await;
    let name = stands_for(&mut one, "/src/web", None, "9").await;
    assert_eq!(name.as_str(), "web");
    let hook = still_waits(&node, "9").await;
    are_apart(&node, [("9", one), ("2", two)], hook, "9").await;
}

/// The window begins a new conversation, and is back before the other session in it. What either had may be the other's.
#[tokio::test]
async fn a_new_conversation_gets_no_mailbox_of_another_session_in_the_process() {
    let root = tempfile::tempdir().unwrap();
    let node = start(&folders(&root));
    let (mut api, _) = node.session("/src/api").await;
    let (mut one, mut two) = (node.client().await, node.client().await);
    stands_for(&mut one, "/src/web", None, "1").await;
    stands_for(&mut two, "/src/web", None, "2").await;
    has_now(&node, "1").await;
    drop((one, two));
    until(&mut api, "web", Presence::Away).await;
    until(&mut api, "web-2", Presence::Away).await;
    let hook = still_waits(&node, "3").await;
    let (mut three, mut two) = (node.client().await, node.client().await);
    let name = stands_for(&mut three, "/src/web", None, "3").await;
    assert_eq!(name.as_str(), "web-3");
    let name = stands_for(&mut two, "/src/web", None, "2").await;
    assert_eq!(name.as_str(), "web-2");
    are_apart(&node, [("3", three), ("2", two)], hook, "3").await;
}

/// The name that it had leads nowhere any more. Its window had another conversation last, but it says which one it has now.
#[tokio::test]
async fn a_session_that_lost_its_mailbox_has_that_of_the_conversation_that_it_stands_for() {
    let root = tempfile::tempdir().unwrap();
    let node = start(&folders(&root));
    let (mut api, _) = node.session("/src/api").await;
    let mut closed = programs(&node, SESSION);
    let enter = enter_for("/src/web", None, "9", false);
    assert_eq!(closed.enters(&enter), "web");
    let mut one = node.client().await;
    let name = stands_for(&mut one, "/src/web", None, "1").await;
    assert_eq!(name.as_str(), "web-2");
    closed.kill(closed.session());
    drop((closed, one));
    until(&mut api, "web-2", Presence::Away).await;
    let mut one = node.client().await;
    let name = stands_for(&mut one, "/src/web", Some("nowhere"), "9").await;
    assert_eq!(name.as_str(), "web");
}

/// Another window has the mailbox of its conversation, so it stays where it is. Whoever enters later, and does not say for certain
/// which conversation it has, does not take the word of that hook for its own.
#[tokio::test]
async fn the_hook_of_a_session_that_stands_for_its_conversation_names_no_newer_one() {
    let root = tempfile::tempdir().unwrap();
    let folders = folders(&root);
    let node = start(&folders);
    let mut other = programs(&node, SESSION);
    let enter = enter_for("/src/web", None, "9", false);
    assert_eq!(other.enters(&enter), "web");
    let mut one = node.client().await;
    let name = stands_for(&mut one, "/src/web", None, "1").await;
    assert_eq!(name.as_str(), "web-2");
    node.stop();
    drop(one);
    let node = start(&folders);
    let (mut one, mut two) = (node.client().await, node.client().await);
    let name = stands_for(&mut one, "/src/web", Some("web-2"), "9").await;
    assert_eq!(name.as_str(), "web-2");
    let hook = still_waits(&node, "9").await;
    let name = resume(&mut two, "/src/web", "2").await;
    assert_eq!(name.as_str(), "web-3");
    are_apart(&node, [("9", one), ("2", two)], hook, "9").await;
    assert!(other.session().runs());
}

/// The mailbox of its conversation was in use as it came, by a session that has closed since. Its hook brings it there, and not
/// the newer one.
#[tokio::test]
async fn a_hook_still_brings_a_session_to_the_mailbox_of_the_conversation_that_it_stands_for() {
    let root = tempfile::tempdir().unwrap();
    let folders = folders(&root);
    let node = start(&folders);
    let mut other = programs(&node, SESSION);
    let enter = enter_for("/src/web", None, "9", false);
    assert_eq!(other.enters(&enter), "web");
    let mut one = node.client().await;
    let name = stands_for(&mut one, "/src/web", None, "1").await;
    assert_eq!(name.as_str(), "web-2");
    node.stop();
    drop(one);
    let node = start(&folders);
    let (mut one, mut two) = (node.client().await, node.client().await);
    // It is back with the name from before, and has gone on meanwhile.
    let name = stands_for(&mut one, "/src/web", Some("web-2"), "9").await;
    assert_eq!(name.as_str(), "web-2");
    let name = stands_for(&mut two, "/src/web", None, "2").await;
    assert_eq!(name.as_str(), "web-3");
    other.kill(other.session());
    drop(other);
    let hook = still_waits(&node, "9").await;
    let named = Reply::Unread(Unread {
        went_to: Some("web".parse().unwrap()),
        ..Unread::default()
    });
    assert_eq!(at_prompt_of(&node, "9").await, named);
    let who = one.ask(&Request::Who).await.unwrap();
    assert!(
        matches!(&who, Reply::Who { name, .. } if name.as_str() == "web"),
        "{who:?}"
    );
    are_apart(&node, [("9", one), ("2", two)], hook, "9").await;
}

/// Some agent programs never start their server with it: it says that later, as they call its tools.
#[tokio::test]
async fn a_session_that_has_said_its_conversation_later_keeps_its_hook() {
    let root = tempfile::tempdir().unwrap();
    let node = start(&folders(&root));
    let (mut api, _) = node.session("/src/api").await;
    let (mut one, mut two) = (node.client().await, node.client().await);
    assert_eq!(enter(&mut one, "/src/web", None).await.as_str(), "web");
    let its = Request::Conversation("1".into());
    one.ask(&its).await.unwrap();
    let _hook = still_waits(&node, "1").await;
    assert_eq!(resume(&mut two, "/src/web", "2").await.as_str(), "web-2");
    send(&mut api, "web-2", "for the second", None).await;
    assert_eq!(at_prompt_of(&node, "2").await, mail(&[("api", 1)]));
}

/// The new one is started with the same old id as the one before, which has not gone yet. Only the hook knows better.
#[tokio::test]
async fn a_server_that_is_started_again_hears_from_the_hook_which_conversation_it_has() {
    let root = tempfile::tempdir().unwrap();
    let node = start(&folders(&root));
    let (mut api, _) = node.session("/src/api").await;
    let (mut old, mut new) = (node.client().await, node.client().await);
    resume(&mut old, "/src/web", "old").await;
    let _hook = still_waits(&node, "1").await;
    let name = resume(&mut new, "/src/web", "old").await;
    drop(old);
    send(&mut api, name.as_str(), "for the new one", None).await;
    assert_eq!(at_prompt_of(&node, "1").await, mail(&[("api", 1)]));
}

/// What does not wait says it too, such as the hook of Antigravity.
#[tokio::test]
async fn a_hook_that_names_its_conversation_changes_no_other_session_in_the_process() {
    let root = tempfile::tempdir().unwrap();
    let node = start(&folders(&root));
    let (mut api, _) = node.session("/src/api").await;
    let (mut one, mut two) = (node.client().await, node.client().await);
    resume(&mut one, "/src/web", "1").await;
    resume(&mut two, "/src/web", "2").await;
    let is_in = Request::InConversation {
        session: session(),
        conversation: "1".into(),
    };
    assert_eq!(node.client().await.ask(&is_in).await.unwrap(), Reply::Noted);
    send(&mut api, "web-2", "for the second", None).await;
    assert_eq!(at_prompt_of(&node, "2").await, mail(&[("api", 1)]));
    assert_eq!(at_prompt_of(&node, "1").await, mail(&[]));
}

/// The one that it is for would never hear it.
#[tokio::test]
async fn no_other_session_in_the_process_hears_the_new_name_of_one() {
    let root = tempfile::tempdir().unwrap();
    let node = start(&folders(&root));
    let (mut api, _) = node.session("/src/api").await;
    let mut web = node.client().await;
    resume(&mut web, "/src/web", "1").await;
    send(&mut api, "web", "for the first", None).await;
    let old = std::mem::replace(&mut web, node.client().await);
    assert_eq!(resume(&mut web, "/src/web", "new").await.as_str(), "web-2");
    drop(old);
    until(&mut api, "web", Presence::Away).await;
    has_now(&node, "1").await;
    let mut other = node.client().await;
    resume(&mut other, "/src/web", "2").await;
    let nothing = mail(&[]);
    for conversation in ["2", "3", "new"] {
        assert_eq!(
            at_prompt_of(&node, conversation).await,
            nothing,
            "{conversation}"
        );
    }
    let named = Reply::Unread(Unread {
        from: vec![("api".parse().unwrap(), 1)],
        went_to: Some("web".parse().unwrap()),
        ..Unread::default()
    });
    assert_eq!(at_prompt_of(&node, "1").await, named);
    assert_eq!(at_prompt_of(&node, "1").await, mail(&[("api", 1)]), "once");
}

/// Then it answers for the newest session of the process, as it always did.
#[tokio::test]
async fn an_older_node_is_asked_for_the_mail_without_the_conversation() {
    let root = tempfile::tempdir().unwrap();
    let folders = folders(&root);
    let older = older_node(&folders, |line| {
        (!line.contains("conversation")).then(|| mail(&[("api", 1)]))
    });
    let mut client = Client::connect(&folders).await.unwrap();
    let unread = Request::Unread {
        session: 42,
        conversation: Some("1".into()),
    };
    assert_eq!(client.ask(&unread).await.unwrap(), mail(&[("api", 1)]));
    drop(client);
    let asked = [
        r#"{"unread":{"session":42,"conversation":"1"}}"#,
        r#"{"unread":{"session":42}}"#,
    ];
    assert_eq!(older.await.unwrap(), asked);
}

/// Each version knew one part more. A node gets all that it knows.
#[tokio::test]
async fn an_older_node_still_hears_which_conversation_a_hook_is_from() {
    let root = tempfile::tempdir().unwrap();
    let folders = folders(&root);
    let older = older_node(&folders, |line| {
        (!line.contains("says_heard")).then_some(Reply::Replaced)
    });
    let wait = |says_heard| Request::Wait {
        session: session(),
        conversation: Some("one".into()),
        says_heard,
    };
    let mut client = Client::connect(&folders).await.unwrap();
    assert_eq!(client.ask(&wait(true)).await.unwrap(), Reply::Replaced);
    drop(client);
    assert_eq!(requests(&older.await.unwrap()), [wait(true), wait(false)]);
}

/// The server of a session asks on a second connection, and the node has heard it. Not on the first one:
/// that is for the session's tools, and a wait there would hold them up.
type Asked = tokio::task::JoinHandle<(Client, Reply)>;

async fn asks(node: &Running, mailbox: &str, server: Client) -> Asked {
    let asked = asks_at_once(server);
    stands(node, mailbox, Presence::Listening).await;
    asked
}

/// What the user sees of a mailbox, asked by a connection that has none: every session here is one of
/// this process, and a server may wait only while its process has one mailbox.
async fn stands(node: &Running, mailbox: &str, expected: Presence) {
    let mut user = node.client().await;
    let end = std::time::Instant::now() + DEADLINE;
    loop {
        let Reply::Status(status) = user.ask(&Request::Status).await.unwrap() else {
            panic!("no status");
        };
        let mut all = status.mailboxes.iter();
        let its = all.find(|(load, _)| load.name.as_str() == mailbox);
        if its.is_some_and(|(_, presence)| *presence == expected) {
            return;
        }
        assert!(
            std::time::Instant::now() < end,
            "{mailbox} never {expected:?}"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

/// Whether it hears nothing, also after the pause between two times that a session is woken.
async fn hears_nothing(asked: &mut Asked) -> bool {
    timeout(Duration::from_millis(3500), asked).await.is_err()
}

/// The same where the node has not woken the session before, so that nothing holds up what it would say.
async fn is_quiet(asked: &mut Asked) -> bool {
    timeout(Duration::from_millis(500), asked).await.is_err()
}

/// A session whose agent program has no hook that waits is woken by its server: that asks for the mail
/// of its own mailbox, and hears what a hook would hear.
#[tokio::test]
async fn a_server_hears_of_the_mail_of_its_mailbox_on_a_second_connection() {
    let root = tempfile::tempdir().unwrap();
    let node = start(&folders(&root));
    let (mut web, _) = node.session("/src/web").await;
    let asked = asks(&node, "web", node.client().await).await;
    let (mut api, _) = node.session("/src/api").await;
    let (mut db, _) = node.session("/src/db").await;
    send(&mut api, "db", "not for web", None).await;
    let mut asked = asked;
    assert!(
        timeout(Duration::from_millis(100), &mut asked)
            .await
            .is_err()
    );
    send(&mut api, "web", "1", None).await;
    let (server, heard) = in_time(asked).await.unwrap();
    assert_eq!(heard, mail(&[("api", 1)]));
    assert_eq!(presence(&mut api, "web").await, Presence::Running);
    // While it does not wait, several may come.
    for text in ["2", "3"] {
        send(&mut api, "web", text, None).await;
    }
    send(&mut db, "web", "4", None).await;
    drop((api, db));
    for gone in ["api", "db"] {
        stands(&node, gone, Presence::Away).await;
    }
    // The same connection asks again, and hears of what waits at once.
    let asked = asks_at_once(server);
    let (server, heard) = in_time(asked).await.unwrap();
    assert_eq!(heard, mail(&[("api", 2), ("db", 1)]));
    let mut asked = asks_at_once(server);
    assert!(hears_nothing(&mut asked).await, "again");
    assert_eq!(inbox(&mut web).await.len(), 4);
}

fn asks_at_once(mut server: Client) -> Asked {
    tokio::spawn(async move {
        let reply = server.ask(&Request::WaitForMail).await.unwrap();
        (server, reply)
    })
}

fn refused(reply: Reply) -> String {
    match reply {
        Reply::Failed(why) => why,
        other => panic!("{other:?}"),
    }
}

/// Nothing in the request says for which mailbox it waits: the node takes the one of the process on the
/// other side of the socket. So a process waits only for its own, and only when that is one.
#[tokio::test]
async fn a_process_waits_only_for_the_one_mailbox_that_it_has() {
    let root = tempfile::tempdir().unwrap();
    let node = start(&folders(&root));
    let wait = Request::WaitForMail;
    // It has none.
    let why = refused(in_time(node.client().await.ask(&wait)).await.unwrap());
    assert_eq!(why, "no session of this process has a mailbox");
    // On the connection that has the mailbox, a wait would hold up the session's tools.
    let (mut web, _) = node.session("/src/web").await;
    let why = refused(in_time(web.ask(&wait)).await.unwrap());
    assert_eq!(why, "it has a mailbox already");
    // It has two.
    let (mut api, _) = node.session("/src/api").await;
    let why = refused(in_time(node.client().await.ask(&wait)).await.unwrap());
    assert_eq!(
        why,
        "the sessions of this process have more than one mailbox"
    );
    assert_eq!(presence(&mut api, "web").await, Presence::Running);
    // Both go on.
    send(&mut api, "web", "hello", None).await;
    assert_eq!(inbox(&mut web).await.len(), 1);
}

/// What wakes no hook wakes no server: a message to all, and one that is in no hurry.
#[tokio::test]
async fn what_wakes_no_hook_reaches_no_server_that_waits() {
    let root = tempfile::tempdir().unwrap();
    let node = start(&folders(&root));
    let (mut web, _) = node.session("/src/web").await;
    let mut asked = asks(&node, "web", node.client().await).await;
    let (mut api, _) = node.session("/src/api").await;
    broadcast(&mut api, &to_all(MessageId::random(), "to all")).await;
    let calm = Request::Send {
        to: vec![("web".parse().unwrap(), MessageId::random())],
        text: Text::from("when you have time"),
        content_type: None,
        in_reply_to: None,
        forward: None,
        no_hurry: true,
        quiet: Vec::new(),
    };
    assert!(matches!(api.ask(&calm).await.unwrap(), Reply::Sent { .. }));
    assert!(is_quiet(&mut asked).await);
    assert_eq!(presence(&mut api, "web").await, Presence::Listening);
    // One that wakes comes, and the inbox has all three.
    send(&mut api, "web", "now", None).await;
    let (_, heard) = in_time(asked).await.unwrap();
    assert!(matches!(heard, Reply::Unread(_)), "{heard:?}");
    assert_eq!(inbox(&mut web).await.len(), 3);
}

/// A session is not woken twice within a few seconds, by its server as little as by its hook.
#[tokio::test]
async fn a_server_that_was_told_is_told_again_only_after_a_pause() {
    let root = tempfile::tempdir().unwrap();
    let node = start(&folders(&root));
    let _web = node.session("/src/web").await;
    let asked = asks(&node, "web", node.client().await).await;
    let (mut api, _) = node.session("/src/api").await;
    send(&mut api, "web", "1", None).await;
    let (server, _) = in_time(asked).await.unwrap();
    let first = Instant::now();
    drop(api);
    stands(&node, "api", Presence::Away).await;
    let asked = asks(&node, "web", server).await;
    let (mut api, _) = node.session("/src/api").await;
    send(&mut api, "web", "2", None).await;
    let (_, heard) = in_time(asked).await.unwrap();
    assert_eq!(heard, mail(&[("api", 1)]));
    assert!(
        first.elapsed() >= Duration::from_millis(2900),
        "{:?}",
        first.elapsed()
    );
}

/// The connection that waits may close before the mail comes, or before it has read the answer. Then
/// nobody was told, and the next one hears it.
#[tokio::test]
async fn what_a_server_did_not_hear_goes_to_the_next_one() {
    let asks = [Request::WaitForMail, Request::WaitForNewestMail];
    for (ends_before, ask) in [true, false].into_iter().zip(asks) {
        // A Mac does not tell the node that nobody reads the answer. The mail goes to the next one there when
        // the connection closes, which this one does not.
        if ends_before && cfg!(target_os = "macos") {
            continue;
        }
        let root = tempfile::tempdir().unwrap();
        let node = start(&folders(&root));
        let _web = node.session("/src/web").await;
        let mut server = UnixStream::connect(node.folders.socket()).await.unwrap();
        let mut request = serde_json::to_vec(&ask).unwrap();
        request.push(b'\n');
        server.write_all(&request).await.unwrap();
        stands(&node, "web", Presence::Listening).await;
        let (mut api, _) = node.session("/src/api").await;
        let _open = if ends_before {
            let server = server.into_std().unwrap();
            // To the node it still seems to wait.
            server.shutdown(Shutdown::Read).unwrap();
            send(&mut api, "web", "hello", None).await;
            Some(server)
        } else {
            drop(server);
            until(&mut api, "web", Presence::Running).await;
            send(&mut api, "web", "hello", None).await;
            None
        };
        drop(api);
        stands(&node, "api", Presence::Away).await;
        // This one reads it, and goes before it has done anything about it.
        let (next, heard) = in_time(asks_at_once(node.client().await)).await.unwrap();
        assert_eq!(heard, mail(&[("api", 1)]), "{ends_before}");
        drop(next);
        let (mut next, heard) = in_time(asks_at_once(node.client().await)).await.unwrap();
        assert_eq!(heard, mail(&[("api", 1)]), "{ends_before}");
        assert_eq!(next.ask(&Request::Heard).await.unwrap(), Reply::Noted);
        drop(next);
        let mut again = asks_at_once(node.client().await);
        assert!(hears_nothing(&mut again).await, "again, {ends_before}");
    }
}

/// What it is told until it says that it has heard, with the newest message that is to wake.
async fn hears_newest(node: &Running) -> (Client, Unread) {
    let mut server = node.client().await;
    let asked = in_time(server.ask(&Request::WaitForNewestMail)).await;
    match asked.unwrap() {
        Reply::Unread(unread) => (server, unread),
        other => panic!("{other:?}"),
    }
}

/// So a server knows whether a later message has come while no node had heard of the ones before. Quiet mail is told with
/// the other, but changes nothing about that.
#[tokio::test]
async fn a_server_hears_which_message_is_the_newest_that_is_to_wake() {
    let root = tempfile::tempdir().unwrap();
    let node = start(&folders(&root));
    let _web = node.session("/src/web").await;
    let (mut api, _) = node.session("/src/api").await;
    let quiet = Request::Send {
        to: vec![("web".parse().unwrap(), MessageId::random())],
        text: Text::from("thank you"),
        content_type: None,
        in_reply_to: None,
        forward: None,
        no_hurry: true,
        quiet: Vec::new(),
    };
    send(&mut api, "web", "1", None).await;
    // The node takes a server for the one of the only session of its process.
    drop(api);
    stands(&node, "api", Presence::Away).await;
    let (server, first) = hears_newest(&node).await;
    assert!(first.newest.is_some());
    drop(server);
    let (mut api, _) = node.session("/src/api").await;
    let sent = api.ask(&quiet).await.unwrap();
    assert!(matches!(sent, Reply::Sent { .. }), "{sent:?}");
    drop(api);
    stands(&node, "api", Presence::Away).await;
    let (server, second) = hears_newest(&node).await;
    assert_eq!((second.total(), second.newest), (2, first.newest));
    drop(server);
    let (mut api, _) = node.session("/src/api").await;
    send(&mut api, "web", "2", None).await;
    drop(api);
    stands(&node, "api", Presence::Away).await;
    let (server, third) = hears_newest(&node).await;
    assert_eq!(third.total(), 3);
    assert!(third.newest > first.newest, "{third:?}");
    drop(server);
}

/// The answer as `bark mcp` of 0.3.0 reads it. It takes no other field, and must stay like this.
#[derive(Debug, serde::Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
enum ReplyOf030 {
    Unread(UnreadOf030),
}

#[derive(Debug, serde::Deserialize)]
#[serde(deny_unknown_fields)]
#[expect(dead_code, reason = "only whether it can be read counts")]
struct UnreadOf030 {
    from: Vec<(String, usize)>,
    notices: usize,
    #[serde(default)]
    listed: usize,
    #[serde(default)]
    pairings: Vec<serde_json::Value>,
    #[serde(default)]
    went_on: bool,
    #[serde(default)]
    went_to: Option<String>,
}

/// A session that stays open while bark is updated goes on with its old server. If that could not read the answer, nothing
/// would wake the session any more.
#[tokio::test]
async fn a_server_of_0_3_0_can_read_of_which_mail_the_node_tells_it() {
    let root = tempfile::tempdir().unwrap();
    let node = start(&folders(&root));
    let _web = node.session("/src/web").await;
    let server = UnixStream::connect(node.folders.socket()).await.unwrap();
    let mut server = tokio::io::BufReader::new(server);
    server.write_all(b"\"wait_for_mail\"\n").await.unwrap();
    stands(&node, "web", Presence::Listening).await;
    let (mut api, _) = node.session("/src/api").await;
    send(&mut api, "web", "1", None).await;
    let mut said = String::new();
    in_time(server.read_line(&mut said)).await.unwrap();
    let ReplyOf030::Unread(unread) = serde_json::from_str(&said).expect(&said);
    assert_eq!(unread.from, [("api".to_owned(), 1)]);
}

/// A newer connection of the same server takes over, as a newer hook does.
#[tokio::test]
async fn a_newer_connection_of_the_server_takes_over() {
    let root = tempfile::tempdir().unwrap();
    let node = start(&folders(&root));
    let _web = node.session("/src/web").await;
    let old = asks(&node, "web", node.client().await).await;
    let new = asks_at_once(node.client().await);
    let (_, heard) = in_time(old).await.unwrap();
    assert_eq!(heard, Reply::Replaced);
    stands(&node, "web", Presence::Listening).await;
    let (mut api, _) = node.session("/src/api").await;
    send(&mut api, "web", "hello", None).await;
    let (_, heard) = in_time(new).await.unwrap();
    assert_eq!(heard, mail(&[("api", 1)]));
}

/// The one that waits is tied to the session, not to a name: when the mailbox gets another name, it hears
/// of the mail under that.
#[tokio::test]
async fn a_server_that_waits_goes_on_with_the_new_name_of_its_mailbox() {
    let root = tempfile::tempdir().unwrap();
    let node = start(&folders(&root));
    let (mut web, _) = node.session("/src/web").await;
    let asked = asks(&node, "web", node.client().await).await;
    let front: SessionName = "front".parse().unwrap();
    let renamed = web.ask(&Request::Rename(front)).await.unwrap();
    assert_eq!(renamed, Reply::Renamed(Renamed::Done));
    stands(&node, "front", Presence::Listening).await;
    let (mut api, _) = node.session("/src/api").await;
    send(&mut api, "front", "hello", None).await;
    let (_, heard) = in_time(asked).await.unwrap();
    assert_eq!(heard, mail(&[("api", 1)]));
}

/// When the session is gone, nothing is left to wake: the connection that waited for it ends, and the
/// mailbox is nobody's.
#[tokio::test]
async fn a_server_does_not_wait_longer_than_its_session_has_its_mailbox() {
    let root = tempfile::tempdir().unwrap();
    let node = start(&folders(&root));
    let (web, _) = node.session("/src/web").await;
    let mut server = node.client().await;
    let waits = tokio::spawn(async move { server.ask(&Request::WaitForMail).await });
    stands(&node, "web", Presence::Listening).await;
    drop(web);
    stands(&node, "web", Presence::Away).await;
    let ended = in_time(waits).await.unwrap();
    assert!(ended.is_err(), "{ended:?}");
    // Mail for it waits, and whoever enters there next and waits hears of it.
    let (mut api, _) = node.session("/src/api").await;
    send(&mut api, "web", "hello", None).await;
    drop(api);
    stands(&node, "api", Presence::Away).await;
    let _web = node.session("/src/web").await;
    let (_, heard) = in_time(asks_at_once(node.client().await)).await.unwrap();
    assert_eq!(heard, mail(&[("api", 1)]));
}

/// What the session has listed, it has seen: its server is not told about that when it waits again. So a
/// session that was woken, lists, and waits again is not woken a second time for the same mail.
#[tokio::test]
async fn what_the_session_has_listed_wakes_its_server_no_more() {
    let root = tempfile::tempdir().unwrap();
    let node = start(&folders(&root));
    let (mut web, _) = node.session("/src/web").await;
    let (mut api, _) = node.session("/src/api").await;
    // Nobody waits, and it comes: as while a session that was woken has not listed yet.
    send(&mut api, "web", "1", None).await;
    drop(api);
    stands(&node, "api", Presence::Away).await;
    assert_eq!(inbox(&mut web).await.len(), 1);
    let mut asked = asks(&node, "web", node.client().await).await;
    assert!(is_quiet(&mut asked).await, "what was listed");
    asked.abort();
    stands(&node, "web", Presence::Running).await;
    // What comes after the list, while its server does not wait yet, is not lost.
    let (mut api, _) = node.session("/src/api").await;
    send(&mut api, "web", "2", None).await;
    drop(api);
    stands(&node, "api", Presence::Away).await;
    let (_, heard) = in_time(asks_at_once(node.client().await)).await.unwrap();
    assert_eq!(heard, mail(&[("api", 1)]));
}

/// The node keeps what it told: one that starts again does not tell the server about the same mail again.
#[tokio::test]
async fn a_node_that_starts_again_tells_a_server_nothing_twice() {
    let root = tempfile::tempdir().unwrap();
    let folders = folders(&root);
    let node = start(&folders);
    let (web, name) = node.session("/src/web").await;
    let asked = asks(&node, "web", node.client().await).await;
    let (mut api, _) = node.session("/src/api").await;
    send(&mut api, "web", "1", None).await;
    // It has heard it, and asks no more: the session was woken, and has not listed yet.
    let (mut server, heard) = in_time(asked).await.unwrap();
    assert_eq!(heard, mail(&[("api", 1)]));
    assert_eq!(server.ask(&Request::Heard).await.unwrap(), Reply::Noted);
    drop((web, api, server));
    node.stop();

    let node = start(&folders);
    let mut web = node.client().await;
    assert_eq!(enter(&mut web, "/src/web", Some(&name)).await, name);
    let mut asked = asks(&node, "web", node.client().await).await;
    assert!(is_quiet(&mut asked).await, "a second time");
    assert_eq!(inbox(&mut web).await.len(), 1, "it still waits there");
}

/// A server says when the session was woken. When the node ends before that, nobody was.
#[tokio::test]
async fn what_a_server_did_not_say_it_heard_is_told_again_after_a_start_of_the_node() {
    let root = tempfile::tempdir().unwrap();
    let folders = folders(&root);
    let node = start(&folders);
    let (web, name) = node.session("/src/web").await;
    let asked = asks(&node, "web", node.client().await).await;
    let (mut api, _) = node.session("/src/api").await;
    send(&mut api, "web", "1", None).await;
    let (server, heard) = in_time(asked).await.unwrap();
    assert_eq!(heard, mail(&[("api", 1)]));
    drop((web, api));
    node.stop();
    drop(server);

    let node = start(&folders);
    let mut web = node.client().await;
    assert_eq!(enter(&mut web, "/src/web", Some(&name)).await, name);
    let (_, heard) = in_time(asks_at_once(node.client().await)).await.unwrap();
    assert_eq!(heard, mail(&[("api", 1)]));
}

/// The session gets another name while its server is about to wake it, and then the server goes.
#[tokio::test]
async fn what_a_server_did_not_hear_goes_with_the_new_name_of_its_mailbox() {
    let root = tempfile::tempdir().unwrap();
    let node = start(&folders(&root));
    let (mut web, _) = node.session("/src/web").await;
    let asked = asks(&node, "web", node.client().await).await;
    let (mut api, _) = node.session("/src/api").await;
    send(&mut api, "web", "hello", None).await;
    let (server, _) = in_time(asked).await.unwrap();
    let renamed = web.ask(&Request::Rename("site".parse().unwrap())).await;
    assert_eq!(renamed.unwrap(), Reply::Renamed(Renamed::Done));
    drop((api, server));
    stands(&node, "api", Presence::Away).await;
    let (_, heard) = in_time(asks_at_once(node.client().await)).await.unwrap();
    assert_eq!(heard, mail(&[("api", 1)]));
}

/// Every few minutes the node forgets whoever is gone, and nobody else.
#[tokio::test]
async fn a_server_that_waits_is_there_after_the_node_has_tidied_up() {
    let root = tempfile::tempdir().unwrap();
    let folders = folders(&root);
    let its = Node::start(&folders, None).await.unwrap();
    // In this runtime, where the time can be moved.
    let node = Running {
        folders,
        stop: None,
        thread: None,
    };
    let test = async {
        let _web = node.session("/src/web").await;
        let mut asked = asks(&node, "web", node.client().await).await;
        tokio::time::pause();
        tokio::time::advance(Duration::from_secs(6 * 60)).await;
        tokio::time::resume();
        assert!(is_quiet(&mut asked).await);
        stands(&node, "web", Presence::Listening).await;
    };
    tokio::select! {
        () = its.run(std::future::pending()) => panic!("the node ended"),
        () = test => {}
    }
}

/// Who asks again has heard the last answer. When it then goes while it waits, that answer is not told again.
#[tokio::test]
async fn what_a_server_has_heard_stays_heard_when_it_goes_later() {
    let root = tempfile::tempdir().unwrap();
    let node = start(&folders(&root));
    let _web = node.session("/src/web").await;
    let asked = asks(&node, "web", node.client().await).await;
    let (mut api, _) = node.session("/src/api").await;
    send(&mut api, "web", "hello", None).await;
    let (server, heard) = in_time(asked).await.unwrap();
    assert_eq!(heard, mail(&[("api", 1)]));
    drop(api);
    stands(&node, "api", Presence::Away).await;
    let asked = asks(&node, "web", server).await;
    asked.abort();
    stands(&node, "web", Presence::Running).await;
    let mut again = asks_at_once(node.client().await);
    assert!(hears_nothing(&mut again).await, "a second time");
}

/// A test wakes with a word of its own, and only a hook can say that. Of a session that its server waits for,
/// the node does not say that nothing would wake it.
#[tokio::test]
async fn a_test_of_a_session_that_its_server_waits_for_says_how_to_try_it() {
    let root = tempfile::tempdir().unwrap();
    let node = start(&folders(&root));
    let _web = node.session("/src/web").await;
    let mut asked = asks(&node, "web", node.client().await).await;
    let test = Request::Test("web".parse().unwrap());
    let Reply::Rejected(why) = node.client().await.ask(&test).await.unwrap() else {
        panic!("it was tested");
    };
    assert!(
        why.starts_with("a message wakes web, through the extension"),
        "{why}"
    );
    assert!(is_quiet(&mut asked).await);
}

/// The same words as in `who`, which tells a session that has ended from one that may come back.
#[tokio::test]
async fn a_test_of_a_session_that_is_not_there_says_whether_it_has_ended() {
    let root = tempfile::tempdir().unwrap();
    let has_ended = Arc::new(AtomicBool::new(false));
    let node = start_closing(&folders(&root), &has_ended, NEVER);
    let (mut api, _) = node.session("/src/api").await;
    let mut web = node.client().await;
    resume(&mut web, "/src/web", "1").await;
    send(&mut api, "web", "stays", None).await;
    drop(web);
    until(&mut api, "web", Presence::Away).await;
    let test = async || {
        let test = Request::Test("web".parse().unwrap());
        match node.client().await.ask(&test).await.unwrap() {
            Reply::Rejected(why) => why,
            other => panic!("{other:?}"),
        }
    };
    assert_eq!(test().await, "web is not connected");
    has_ended.store(true, Ordering::Relaxed);
    assert_eq!(test().await, "web is closed");
    let mut web = node.client().await;
    resume(&mut web, "/src/web", "1").await;
    let waiting = inbox(&mut web).await;
    ack(&mut web, &waiting[0]).await;
    drop(web);
    until_others_are(&mut api, &[]).await;
    assert_eq!(test().await, "the session web ended just now");
}

/// How long after the end of its session an empty mailbox closes, in these tests.
const SOON: Duration = Duration::from_millis(400);

const NEVER: Duration = Duration::from_secs(24 * 60 * 60);

/// A node that takes every process of these tests for ended while this says so, and one of nobody known a moment
/// after `unknown`.
fn start_closing(folders: &Folders, has_ended: &Arc<AtomicBool>, unknown: Duration) -> Running {
    let has_ended = Arc::clone(has_ended);
    start_with(folders, move |node| {
        node.settled_after(Duration::ZERO, Duration::ZERO)
            .closes(SOON, unknown, move |_| has_ended.load(Ordering::Relaxed))
    })
}

async fn until_others_are(client: &mut Client, expected: &[&str]) {
    let since = Instant::now();
    loop {
        let others = others(client).await;
        if others == expected {
            return;
        }
        assert!(since.elapsed() < DEADLINE, "{others:?}, not {expected:?}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// Long enough for it to close by mistake.
async fn a_while() {
    tokio::time::sleep(SOON * 3).await;
}

/// `/mcp reconnect`, a server that is started again, or one of Codex between two turns: the connection ends, and
/// the process that lasts as long as the session does not.
#[tokio::test]
async fn an_empty_mailbox_closes_after_the_end_of_its_session_and_not_of_a_connection() {
    let root = tempfile::tempdir().unwrap();
    let has_ended = Arc::new(AtomicBool::new(false));
    let node = start_closing(&folders(&root), &has_ended, NEVER);
    let (mut api, _) = node.session("/src/api").await;
    let mut web = node.client().await;
    assert_eq!(resume(&mut web, "/src/web", "1").await.as_str(), "web");
    drop(web);
    until(&mut api, "web", Presence::Away).await;
    a_while().await;
    assert_eq!(others(&mut api).await, ["web"], "its process runs");

    let ended = Instant::now();
    has_ended.store(true, Ordering::Relaxed);
    tokio::time::sleep(SOON / 2).await;
    if ended.elapsed() < SOON {
        assert_eq!(others(&mut api).await, ["web"], "somebody may come back");
    }
    until_others_are(&mut api, &[]).await;
    assert!(ended.elapsed() >= SOON);
    let mut web = node.client().await;
    assert_eq!(resume(&mut web, "/src/web", "1").await.as_str(), "web");
    a_while().await;
    assert_eq!(others(&mut api).await, ["web"], "it is connected");
}

/// The sessions come back one after the other, and one may take long.
#[tokio::test]
async fn a_node_that_starts_again_closes_nothing_of_sessions_that_run() {
    let root = tempfile::tempdir().unwrap();
    let folders = folders(&root);
    let has_ended = Arc::new(AtomicBool::new(false));
    let node = start_closing(&folders, &has_ended, Duration::ZERO);
    let (mut one, mut two) = (node.client().await, node.client().await);
    resume(&mut one, "/src/web", "1").await;
    resume(&mut two, "/src/web", "2").await;
    drop((one, two));
    node.stop();

    let node = start_closing(&folders, &has_ended, Duration::ZERO);
    let (mut api, _) = node.session("/src/api").await;
    a_while().await;
    assert_eq!(others(&mut api).await, ["web", "web-2"]);
    let mut two = node.client().await;
    let name = comes_back(&mut two, "/src/web", Some("web-2"), "2").await;
    assert_eq!(name.as_str(), "web-2");
}

/// It comes back in the last moment, and ends again before the node looks. With its own conversation, or because
/// another window goes on with that.
#[tokio::test]
async fn a_session_that_was_back_between_two_looks_has_all_the_time_again() {
    let after = SOON * 5;
    for moves in [false, true] {
        let root = tempfile::tempdir().unwrap();
        let node = start_with(&folders(&root), move |node| {
            node.settled_after(Duration::ZERO, Duration::ZERO)
                .closes(after, NEVER, |_| true)
        });
        let (mut api, _) = node.session("/src/api").await;
        let (mut web, mut two) = (node.client().await, node.client().await);
        assert_eq!(resume(&mut web, "/src/web", "1").await.as_str(), "web");
        if moves {
            assert_eq!(resume(&mut two, "/src/web", "2").await.as_str(), "web-2");
        }
        let ended = Instant::now();
        drop(web);
        until(&mut api, "web", Presence::Away).await;
        tokio::time::sleep((after * 9 / 10).saturating_sub(ended.elapsed())).await;
        let there = others(&mut api).await;
        if ended.elapsed() < after {
            assert!(there.contains(&"web".to_owned()), "it closed too early");
        }
        if moves {
            // Not by its hook, which is slower: a look in between would hide that the time goes on.
            let says = two.ask(&Request::Conversation("1".into())).await;
            assert_eq!(says.unwrap(), Reply::Entered("web".parse().unwrap()));
        } else {
            assert_eq!(resume(&mut two, "/src/web", "1").await.as_str(), "web");
        }
        assert_eq!(others(&mut api).await, ["web"]);
        let ended = Instant::now();
        drop(two);
        until_others_are(&mut api, &[]).await;
        let passed = ended.elapsed();
        assert!(
            passed >= after,
            "from another mailbox: {moves}, after {passed:?}"
        );
    }
}

/// The time that a machine slept is no time in which somebody could have come back.
#[tokio::test]
async fn a_machine_that_slept_closes_nothing_of_sessions_that_run() {
    let root = tempfile::tempdir().unwrap();
    let has_ended = Arc::new(AtomicBool::new(false));
    let (ahead, clock) = movable();
    let slept = Arc::clone(&ahead);
    let its = Arc::clone(&has_ended);
    let node = start_with(&folders(&root), move |node| {
        node.settled_after(Duration::ZERO, Duration::ZERO)
            .closes(SOON, NEVER, move |_| its.load(Ordering::Relaxed))
            .clock(clock)
            .clocks(move || Some(Duration::from_secs(slept.load(Ordering::Relaxed))))
    });
    let (mut api, _) = node.session("/src/api").await;
    let mut web = node.client().await;
    resume(&mut web, "/src/web", "1").await;
    drop(web);
    until(&mut api, "web", Presence::Away).await;
    // The node reads the clocks once before, so that it notices.
    tokio::time::sleep(Duration::from_millis(1200)).await;
    ahead.store(8 * 60 * 60, Ordering::Relaxed);
    tokio::time::sleep(Duration::from_millis(1200)).await;
    assert_eq!(others(&mut api).await, ["web"]);
    // Nor is the minute over because of it.
    let ended = Instant::now();
    has_ended.store(true, Ordering::Relaxed);
    ahead.store(16 * 60 * 60, Ordering::Relaxed);
    until_others_are(&mut api, &[]).await;
    assert!(ended.elapsed() >= SOON, "{:?}", ended.elapsed());
}

/// The server is what lasts as long as a session of Codex. It is started anew when the next turn comes.
#[tokio::test]
async fn a_session_of_codex_that_comes_back_in_time_keeps_its_mailbox_and_name() {
    let root = tempfile::tempdir().unwrap();
    let has_ended = Arc::new(AtomicBool::new(false));
    let its = Arc::clone(&has_ended);
    let node = start_with(&folders(&root), move |node| {
        let own = i32::try_from(std::process::id()).unwrap();
        node.settled_after(Duration::ZERO, Duration::ZERO)
            .closes(SOON, NEVER, move |process| {
                // What Codex runs all servers from never ends here.
                process.pid == own && its.load(Ordering::Relaxed)
            })
    });
    let thread = |conversation: &str| Request::Enter {
        folder: "/src/web".into(),
        before: None,
        conversation: Some(conversation.into()),
        window: None,
        agent: Some("codex".parse().unwrap()),
        shares_parent: true,
        starters: None,
        is_certain: false,
    };
    let (mut api, _) = node.session("/src/api").await;
    let web = || Reply::Entered("web".parse().unwrap());
    let mut one = node.client().await;
    assert_eq!(one.ask(&thread("1")).await.unwrap(), web());
    drop(one);
    until(&mut api, "web", Presence::Away).await;
    has_ended.store(true, Ordering::Relaxed);
    tokio::time::sleep(SOON / 4).await;
    let mut one = node.client().await;
    assert_eq!(one.ask(&thread("1")).await.unwrap(), web());
    a_while().await;
    assert_eq!(others(&mut api).await, ["web"]);
    // Its window is closed.
    drop(one);
    until_others_are(&mut api, &[]).await;
    let mut two = node.client().await;
    assert_eq!(two.ask(&thread("2")).await.unwrap(), web(), "a free name");
    let mut one = node.client().await;
    let one = one.ask(&thread("1")).await.unwrap();
    assert_eq!(one, Reply::Entered("web-2".parse().unwrap()));
}

/// An older bark did not write down whose a mailbox is. So the node waits for all who may come back.
#[tokio::test]
async fn a_mailbox_of_nobody_known_closes_a_while_after_the_start_of_the_node() {
    let root = tempfile::tempdir().unwrap();
    let folders = folders(&root);
    let has_ended = Arc::new(AtomicBool::new(false));
    start(&folders).stop();
    {
        let mut store = store(&folders).await;
        for _ in 0..2 {
            store.enter(Path::new("/src/web"), None).await.unwrap();
        }
        store.close().await.unwrap();
    }
    let started = Instant::now();
    let unknown = SOON * 4;
    let node = start_closing(&folders, &has_ended, unknown);
    let mut api = node.client().await;
    resume(&mut api, "/src/api", "1").await;
    a_while().await;
    if started.elapsed() < unknown {
        assert_eq!(others(&mut api).await, ["web", "web-2"]);
    }
    let mut web = node.client().await;
    let web_2 = "web-2".parse().unwrap();
    assert_eq!(enter(&mut web, "/src/web", Some(&web_2)).await, web_2);
    until_others_are(&mut api, &["web-2"]).await;
    assert!(
        started.elapsed() >= unknown + SOON,
        "then its minute begins"
    );
}

/// An older bark did not write down whose they are, and no conversation leads there. Whoever takes the name gets the
/// mail, but not before all who run had the time to come back, and never from one that did.
#[tokio::test]
async fn the_mailbox_of_a_session_that_closed_before_the_update_can_be_taken_over() {
    let root = tempfile::tempdir().unwrap();
    let folders = folders(&root);
    let has_ended = Arc::new(AtomicBool::new(false));
    // It makes the key of the database.
    let node = start(&folders);
    drop(node.client().await);
    node.stop();
    // As that bark wrote them: without a process or a conversation.
    let mut older = store(&folders).await;
    for _ in 0..2 {
        older.enter(Path::new("/src/web"), None).await.unwrap();
    }
    older.close().await.unwrap();
    let node = start(&folders);
    let (mut api, _) = node.session("/src/api").await;
    for name in ["web", "web-2"] {
        assert_eq!(
            send(&mut api, name, name, None).await.state,
            Sent::Delivered
        );
    }
    drop(api);
    node.stop();

    let started = Instant::now();
    let unknown = SOON * 4;
    let node = start_closing(&folders, &has_ended, unknown);
    let web_2 = "web-2".parse().unwrap();
    let mut open = node.client().await;
    assert_eq!(enter(&mut open, "/src/web", Some(&web_2)).await, web_2);
    // By now the node has begun to count.
    let runs = Instant::now();
    let mut new = node.client().await;
    assert_eq!(resume(&mut new, "/src/web", "1").await.as_str(), "web-3");
    let takes = |name: &str| Request::Rename(name.parse().unwrap());
    let mut elsewhere = node.client().await;
    assert_eq!(enter(&mut elsewhere, "/src/db", None).await.as_str(), "db");
    let early = new.ask(&takes("web")).await.unwrap();
    let of_one_that_is_back = new.ask(&takes("web-2")).await.unwrap();
    let from_elsewhere = elsewhere.ask(&takes("web")).await.unwrap();
    if started.elapsed() < unknown {
        // Only here does it help to wait.
        let Reply::Rejected(why) = early else {
            panic!("{early:?}");
        };
        assert!(why.contains("try again in some minutes"), "{why}");
        assert_eq!(of_one_that_is_back, Reply::Renamed(Renamed::Taken));
        assert!(
            matches!(from_elsewhere, Reply::Rejected(_)),
            "{from_elsewhere:?}"
        );
        assert_eq!(texts(&inbox(&mut new).await), [""; 0]);
    }
    tokio::time::sleep((unknown + SOON).saturating_sub(runs.elapsed())).await;
    let of_one_that_runs = new.ask(&takes("web-2")).await.unwrap();
    assert_eq!(of_one_that_runs, Reply::Renamed(Renamed::Taken));
    let taken = new.ask(&takes("web")).await.unwrap();
    assert_eq!(taken, Reply::Renamed(Renamed::Done));
    assert_eq!(texts(&inbox(&mut new).await), ["web"]);
    assert_eq!(texts(&inbox(&mut open).await), ["web-2"]);

    // Its session was only slow to come back. It gets a mailbox of its own, whose name tells it that it moved.
    let web = "web".parse().unwrap();
    let mut late = node.client().await;
    let name = enter(&mut late, "/src/web", Some(&web)).await;
    assert!(name != web && name != web_2, "{name}");
    assert_eq!(texts(&inbox(&mut late).await), [""; 0]);
    assert_eq!(texts(&inbox(&mut new).await), ["web"]);
}

/// Who takes the name from another folder has nothing to do with the mail of that one.
#[tokio::test]
async fn d23_the_name_of_an_ended_session_is_free_for_one_of_another_folder() {
    let root = tempfile::tempdir().unwrap();
    let has_ended = Arc::new(AtomicBool::new(false));
    let node = start_closing(&folders(&root), &has_ended, Duration::ZERO);
    let (mut api, _) = node.session("/src/api").await;
    let mut web = node.client().await;
    resume(&mut web, "/src/web", "1").await;
    let id = own_id(&mut web).await;
    let sent = send(&mut api, "web", "for web", None).await;
    assert_eq!(sent.state, Sent::Delivered);
    let takes = Request::Rename("web".parse().unwrap());
    let taken = Reply::Renamed(Renamed::Taken);
    assert_eq!(api.ask(&takes).await.unwrap(), taken, "it is there");
    drop(web);
    until(&mut api, "web", Presence::Away).await;

    has_ended.store(true, Ordering::Relaxed);
    let (before, mut late) = (own_id(&mut api).await, node.client().await);
    assert_eq!(
        api.ask(&takes).await.unwrap(),
        Reply::Renamed(Renamed::Done)
    );
    assert_eq!(own_id(&mut api).await, before);
    assert_eq!(texts(&inbox(&mut api).await), [""; 0]);
    has_ended.store(false, Ordering::Relaxed);
    assert_eq!(resume(&mut late, "/src/web", "1").await.as_str(), "web-2");
    assert_eq!(own_id(&mut late).await, id);
    assert_eq!(texts(&inbox(&mut late).await), ["for web"]);
}

/// Their tools take no other ids. The answer and the copies have those too.
#[tokio::test]
async fn copies_for_an_asker_with_older_tools_have_ids_that_it_can_read() {
    let root = tempfile::tempdir().unwrap();
    let node = start(&folders(&root));
    let (mut api, _) = node.session("/src/api").await;
    let (mut web, _) = node.session("/src/web").await;
    let its = own_id(&mut api).await;
    for (id, version) in [
        (MessageId::random().for_older(), "4"),
        (MessageId::random(), "7"),
    ] {
        let copies = broadcast(&mut api, &to_all(id, "hello")).await;
        assert_eq!(&copies[0].1.to_string()[14..15], version);
        let got = inbox(&mut web).await;
        let copy = &got.last().unwrap().message;
        assert_eq!((copy.id, copy.from_id), (copies[0].1, Some(its)));
    }
}

/// Of two that want it only the first one gets it, and it keeps it, also while it is away: the session that had it comes back
/// with its conversation and gets another one.
#[tokio::test]
async fn a_mailbox_of_nobody_known_is_taken_over_once_and_for_good() {
    let root = tempfile::tempdir().unwrap();
    let folders = folders(&root);
    // It makes the key of the database.
    let node = start(&folders);
    drop(node.client().await);
    node.stop();
    // As an older bark wrote it: without a process, but a hook had named the conversation.
    let mut older = store(&folders).await;
    let comer = Comer {
        conversation: Some("1"),
        ..Comer::default()
    };
    let web = older.enter_as(Path::new("/src/web"), &comer).await.unwrap();
    older.confirms(&web, "1").await.unwrap();
    older.close().await.unwrap();

    let has_ended = Arc::new(AtomicBool::new(false));
    let node = start_closing(&folders, &has_ended, Duration::ZERO);
    let (mut api, _) = node.session("/src/api").await;
    assert_eq!(
        send(&mut api, "web", "old", None).await.state,
        Sent::Delivered
    );
    // All clients here are one process. So only another agent program makes it another window.
    let enter = |conversation: &str, agent: &str| Request::Enter {
        folder: "/src/web".into(),
        before: None,
        conversation: Some(conversation.into()),
        window: None,
        agent: Some(agent.parse().unwrap()),
        shares_parent: false,
        starters: None,
        is_certain: false,
    };
    let mut first = node.client().await;
    let entered = first.ask(&enter("2", "claude")).await.unwrap();
    assert_eq!(entered, Reply::Entered("web-2".parse().unwrap()));
    let mut second = node.client().await;
    assert_eq!(resume(&mut second, "/src/web", "3").await.as_str(), "web-3");
    let takes = Request::Rename(web.clone());
    for (who, client, expected) in [
        ("the first", &mut first, Renamed::Done),
        ("the second", &mut second, Renamed::Taken),
    ] {
        let renamed = client.ask(&takes).await.unwrap();
        assert_eq!(renamed, Reply::Renamed(expected), "{who}");
    }

    assert_eq!(texts(&inbox(&mut second).await), [""; 0]);

    // While the first one is there, nobody else gets it anyway.
    drop(first);
    stands(&node, "web", Presence::Away).await;
    let mut late = node.client().await;
    let entered = late.ask(&enter("1", "codex")).await.unwrap();
    assert_eq!(entered, Reply::Entered("web-4".parse().unwrap()));
    let mut first = node.client().await;
    let entered = first.ask(&enter("2", "claude")).await.unwrap();
    assert_eq!(entered, Reply::Entered(web));
    assert_eq!(
        send(&mut api, "web", "new", None).await.state,
        Sent::Delivered
    );
    assert_eq!(texts(&inbox(&mut first).await), ["old", "new"]);
    assert_eq!(texts(&inbox(&mut late).await), [""; 0]);
}

/// Mail waits for whoever goes on with the session, and an answer for who asked. When that is over, the mailbox
/// closes without anybody coming back.
#[tokio::test]
async fn a_mailbox_with_mail_or_an_open_question_stays_until_that_is_over() {
    let root = tempfile::tempdir().unwrap();
    let has_ended = Arc::new(AtomicBool::new(true));
    let node = start_closing(&folders(&root), &has_ended, NEVER);
    let (mut api, _) = node.session("/src/api").await;
    let (mut one, mut two) = (node.client().await, node.client().await);
    assert_eq!(resume(&mut one, "/src/web", "1").await.as_str(), "web");
    assert_eq!(resume(&mut two, "/src/web", "2").await.as_str(), "web-2");
    send(&mut api, "web", "for the first", None).await;
    let question = send(&mut two, "api", "a question", None).await;
    drop((one, two));
    for name in ["web", "web-2"] {
        until(&mut api, name, Presence::Away).await;
    }
    a_while().await;
    assert_eq!(others(&mut api).await, ["web", "web-2"]);
    assert_eq!(texts(&inbox(&mut api).await), ["a question"]);
    assert_eq!(end(&mut api, question.id).await, Acked::Now);
    until_others_are(&mut api, &["web"]).await;
    // Its answer comes later, and opens it for the session that asked.
    let answer = send(&mut api, "web-2", "the answer", Some(question.id)).await;
    assert_eq!(answer.state, Sent::Delivered);
    a_while().await;
    assert_eq!(others(&mut api).await, ["web", "web-2"]);
    let (mut one, mut two) = (node.client().await, node.client().await);
    assert_eq!(resume(&mut two, "/src/web", "2").await.as_str(), "web-2");
    assert_eq!(resume(&mut one, "/src/web", "1").await.as_str(), "web");
    assert_eq!(texts(&inbox(&mut two).await), ["the answer"]);
    let waiting = inbox(&mut one).await;
    assert_eq!(texts(&waiting), ["for the first"]);
    ack(&mut one, &waiting[0]).await;
    drop(one);
    until_others_are(&mut api, &["web-2"]).await;
}

/// A new session has the name of the one that closed. When that comes back, it goes by another one, and hears so:
/// from its hook, or in the answer to what it says itself about its conversation.
#[tokio::test]
async fn a_session_hears_that_its_closed_mailbox_opened_under_another_name() {
    for says_itself in [false, true] {
        let root = tempfile::tempdir().unwrap();
        let has_ended = Arc::new(AtomicBool::new(true));
        let node = start_closing(&folders(&root), &has_ended, NEVER);
        let (mut api, _) = node.session("/src/api").await;
        let mut one = node.client().await;
        assert_eq!(resume(&mut one, "/src/web", "1").await.as_str(), "web");
        drop(one);
        until_others_are(&mut api, &[]).await;
        let mut two = node.client().await;
        assert_eq!(resume(&mut two, "/src/web", "2").await.as_str(), "web");
        assert_eq!(went_to(&node).await, None);
        let mut one = node.client().await;
        assert_eq!(resume(&mut one, "/src/web", "1").await.as_str(), "web-2");
        if says_itself {
            let says = Request::Conversation("1".into());
            let name = Reply::Entered("web-2".parse().unwrap());
            assert_eq!(one.ask(&says).await.unwrap(), name);
            assert_eq!(one.ask(&says).await.unwrap(), Reply::Noted, "once");
        } else {
            assert_eq!(went_to(&node).await.as_deref(), Some("web-2"));
        }
        assert_eq!(went_to(&node).await, None, "once");
    }
}

/// Its server said a new conversation first, and got the name of the closed mailbox to which its hook sends it, or
/// what it says itself later. For the session and for those who write to it nothing changes.
#[tokio::test]
async fn a_session_whose_hook_names_a_closed_conversation_keeps_the_name_of_that() {
    for says_itself in [false, true] {
        let root = tempfile::tempdir().unwrap();
        let has_ended = Arc::new(AtomicBool::new(true));
        let node = start_closing(&folders(&root), &has_ended, NEVER);
        let (mut api, _) = node.session("/src/api").await;
        let mut web = node.client().await;
        assert_eq!(resume(&mut web, "/src/web", "1").await.as_str(), "web");
        drop(web);
        until_others_are(&mut api, &[]).await;
        let mut web = node.client().await;
        assert_eq!(resume(&mut web, "/src/web", "new").await.as_str(), "web");
        send(&mut api, "web", "in between", None).await;
        if says_itself {
            let says = web.ask(&Request::Conversation("1".into())).await;
            assert_eq!(says.unwrap(), Reply::Noted, "it has the name that it knows");
        } else {
            has_now(&node, "1").await;
        }
        assert_eq!(others(&mut api).await, ["web"]);
        assert_eq!(went_to(&node).await, None, "it has the name that it knows");
        send(&mut api, "web", "afterwards", None).await;
        let all = inbox(&mut web).await;
        assert_eq!(texts(&all), ["in between", "afterwards"]);
        for message in &all {
            ack(&mut web, message).await;
        }
        drop(web);
        until_others_are(&mut api, &[]).await;
        let mut web = node.client().await;
        assert_eq!(resume(&mut web, "/src/web", "1").await.as_str(), "web");
    }
}

/// The node starts again before anybody has told it.
#[tokio::test]
async fn a_new_name_is_still_told_after_a_start_of_the_node() {
    let root = tempfile::tempdir().unwrap();
    let folders = folders(&root);
    let has_ended = Arc::new(AtomicBool::new(true));
    let node = start_closing(&folders, &has_ended, NEVER);
    let (mut api, _) = node.session("/src/api").await;
    let mut one = node.client().await;
    resume(&mut one, "/src/web", "1").await;
    drop(one);
    until_others_are(&mut api, &[]).await;
    let mut two = node.client().await;
    assert_eq!(resume(&mut two, "/src/web", "2").await.as_str(), "web");
    let mut one = node.client().await;
    let web_2 = resume(&mut one, "/src/web", "1").await;
    assert_eq!(web_2.as_str(), "web-2");
    has_ended.store(false, Ordering::Relaxed);
    drop((api, one, two));
    node.stop();
    let node = start_closing(&folders, &has_ended, NEVER);
    let mut one = node.client().await;
    assert_eq!(enter(&mut one, "/src/web", Some(&web_2)).await, web_2);
    assert_eq!(went_to(&node).await.as_deref(), Some("web-2"));
    assert_eq!(went_to(&node).await, None, "once");
}

/// A message opens it for 7 days. After that nothing is sent.
#[tokio::test]
async fn a_message_to_a_session_whose_mailbox_closed_long_ago_says_when_that_ended() {
    let (ahead, clock) = movable();
    let root = tempfile::tempdir().unwrap();
    let node = start_with(&folders(&root), |node| {
        node.settled_after(Duration::ZERO, Duration::ZERO)
            .closes(SOON, NEVER, |_| true)
            .clock(clock)
    });
    let (mut api, _) = node.session("/src/api").await;
    let mut web = node.client().await;
    resume(&mut web, "/src/web", "1").await;
    drop(web);
    until_others_are(&mut api, &[]).await;
    let sent = send(&mut api, "web", "are you there?", None).await;
    assert_eq!(sent.state, Sent::Delivered);
    assert_eq!(others(&mut api).await, ["web"]);
    let mut web = node.client().await;
    assert_eq!(resume(&mut web, "/src/web", "1").await.as_str(), "web");
    assert_eq!(texts(&inbox(&mut web).await), ["are you there?"]);
    assert_eq!(end(&mut web, sent.id).await, Acked::Now);
    drop(web);
    until_others_are(&mut api, &[]).await;
    ahead.store(8 * 24 * 60 * 60, Ordering::Relaxed);
    for (to, why) in [
        ("web", "the session web ended 8 days ago"),
        ("db", "no session has the name db"),
    ] {
        assert_eq!(rejected(&mut api, &to_several(&[to], None)).await, why);
    }
    assert!(others(&mut api).await.is_empty());
}

/// A connection that ends says nothing, and neither does a start of the node: only the process does.
#[tokio::test]
async fn the_node_says_which_sessions_have_ended() {
    let root = tempfile::tempdir().unwrap();
    let has_ended = Arc::new(AtomicBool::new(false));
    let node = start_closing(&folders(&root), &has_ended, NEVER);
    let (mut api, _) = node.session("/src/api").await;
    let mut web = node.client().await;
    resume(&mut web, "/src/web", "1").await;
    let sent = send(&mut api, "web", "stays", None).await;
    drop(web);
    until(&mut api, "web", Presence::Away).await;
    let ended = |sessions: &[&str], messages| Reply::Ended {
        sessions: sessions.iter().map(|it| it.parse().unwrap()).collect(),
        messages,
    };
    let question = Request::Ended(vec![sent.id, MessageId::random()]);
    assert_eq!(api.ask(&question).await.unwrap(), ended(&[], Vec::new()));
    has_ended.store(true, Ordering::Relaxed);
    let web = ended(&["web"], vec![sent.id]);
    assert_eq!(api.ask(&question).await.unwrap(), web);
}

/// The minute is that after the last end. Somebody was back in between, and may be back again.
#[tokio::test]
async fn the_time_until_a_mailbox_closes_begins_anew_when_its_session_runs_again() {
    let after = SOON * 5;
    let root = tempfile::tempdir().unwrap();
    let has_ended = Arc::new(AtomicBool::new(true));
    let said = Arc::clone(&has_ended);
    let node = start_with(&folders(&root), move |node| {
        node.settled_after(Duration::ZERO, Duration::ZERO)
            .closes(after, NEVER, move |_| said.load(Ordering::Relaxed))
    });
    let (mut api, _) = node.session("/src/api").await;
    let mut web = node.client().await;
    resume(&mut web, "/src/web", "1").await;
    drop(web);
    until(&mut api, "web", Presence::Away).await;
    tokio::time::sleep(after / 3).await;
    has_ended.store(false, Ordering::Relaxed);
    tokio::time::sleep(after * 2 / 3).await;
    let again = Instant::now();
    has_ended.store(true, Ordering::Relaxed);
    tokio::time::sleep(after / 2).await;
    let others = others(&mut api).await;
    if again.elapsed() < after {
        assert_eq!(others, ["web"]);
    }
    until_others_are(&mut api, &[]).await;
}

/// Each new session has a mailbox of its own, so there may be dozens of closed ones. Only those that run, and those
/// in which something waits, are worth a word.
#[tokio::test]
async fn of_many_closed_sessions_only_those_with_mail_are_listed() {
    let root = tempfile::tempdir().unwrap();
    let has_ended = Arc::new(AtomicBool::new(true));
    let node = start_closing(&folders(&root), &has_ended, NEVER);
    let (mut api, _) = node.session("/src/api").await;
    let mut sessions = Vec::new();
    for number in 0..30 {
        let mut client = node.client().await;
        let name = resume(&mut client, "/src/web", &number.to_string()).await;
        sessions.push((client, name));
    }
    let name = sessions[17].1.to_string();
    send(&mut api, &name, "for one of them", None).await;
    let runs = sessions.remove(3);
    drop(sessions);
    let mut expected = [name.as_str(), runs.1.as_str()];
    expected.sort_unstable();
    until_others_are(&mut api, &expected).await;
    a_while().await;
    assert_eq!(others(&mut api).await, expected);
}

/// The disk may be slow, and until it has the data the node answers nobody.
#[tokio::test]
async fn it_waits_for_the_disk_once_for_each_request() {
    static SYNCS: AtomicUsize = AtomicUsize::new(0);
    let root = tempfile::tempdir().unwrap();
    let node = start_with(&folders(&root), |node| {
        // For the thread of the node, which ends with the test.
        std::mem::forget(count(&SYNCS));
        node.settled_after(Duration::ZERO, Duration::ZERO)
    });
    let (mut api, _) = node.session("/src/api").await;
    let (mut web, _) = node.session("/src/web").await;
    let (_ops, _) = node.session("/src/ops").await;
    let syncs = || SYNCS.swap(0, Ordering::Relaxed);
    syncs();

    let ids = [MessageId::random(), MessageId::random()];
    let names = ["web", "ops"].map(|name| name.parse().unwrap());
    let request = Request::Send {
        to: names.into_iter().zip(ids).collect(),
        text: Text::from("hello"),
        content_type: None,
        in_reply_to: None,
        forward: None,
        no_hurry: false,
        quiet: Vec::new(),
    };
    for (what, times) in [("send", 1), ("the same again", 0)] {
        let Reply::Sent { outcomes, .. } = api.ask(&request).await.unwrap() else {
            panic!("not sent");
        };
        let all_there = outcomes.iter().all(|it| it.state == Sent::Delivered);
        assert!(all_there, "{what}: {outcomes:?}");
        assert_eq!(syncs(), times, "{what}");
    }
    for (what, times) in [("inbox", 1), ("the same again", 0)] {
        web.ask(&Request::Inbox { after: 0 }).await.unwrap();
        assert_eq!(syncs(), times, "{what}");
    }
    let answer = send(&mut web, "api", "yes", Some(ids[0])).await;
    assert_eq!(answer.answered, Some(Acked::Now));
    assert_eq!(syncs(), 1, "reply");
    api.ask(&Request::Inbox { after: 0 }).await.unwrap();
    syncs();
    let ended = api.ask(&Request::Ack(vec![answer.id])).await.unwrap();
    assert!(matches!(ended, Reply::Acked(all) if all == [Acked::Now]));
    assert_eq!(syncs(), 1, "ack");
    node.stop();
}

/// Who asks again wants to know how it stands now: by then there may be room.
#[tokio::test]
async fn what_is_sent_again_is_delivered_if_there_is_room_now() {
    static LATER: AtomicU64 = AtomicU64::new(0);
    const DAYS: u64 = 24 * 60 * 60;
    let mut fates = Vec::new();
    for to_all in [false, true] {
        LATER.store(0, Ordering::Relaxed);
        let root = tempfile::tempdir().unwrap();
        let folders = folders(&root);
        folders.prepare().unwrap();
        fs::write(
            folders.config.join("config.toml"),
            "mailbox_max_messages = 1",
        )
        .unwrap();
        let node = start_with(&folders, |node| {
            node.settled_after(Duration::ZERO, Duration::ZERO)
                .clock(|| SystemTime::now() + Duration::from_secs(LATER.load(Ordering::Relaxed)))
        });
        let (mut api, _) = node.session("/src/api").await;
        let (_web, _) = node.session("/src/web").await;
        send(&mut api, "web", "first", None).await;
        // The first one has a minute left, and what comes now has more.
        LATER.store(30 * DAYS - 60, Ordering::Relaxed);
        let id = MessageId::random();
        let request = if to_all {
            self::to_all(id, "hello")
        } else {
            Request::Send {
                to: vec![("web".parse().unwrap(), id)],
                text: Text::from("hello"),
                content_type: None,
                in_reply_to: None,
                forward: None,
                no_hurry: false,
                quiet: Vec::new(),
            }
        };
        for later in [0, 120] {
            LATER.fetch_add(later, Ordering::Relaxed);
            fates.push(match api.ask(&request).await.unwrap() {
                Reply::Sent { outcomes, .. } => outcomes[0].state,
                Reply::Broadcast(copies) => copies[0].1.state,
                other => panic!("{other:?}"),
            });
        }
        node.stop();
    }
    let expected = [Sent::Queued, Sent::Delivered];
    assert_eq!(fates, [expected, expected].concat());
}

/// A node whose time stands still, until a test sets it to this many seconds after the start. It started before
/// every session.
fn start_later(folders: &Folders) -> (Running, Arc<AtomicU64>) {
    start_later_since(folders, 0)
}

/// The same, as if the node had started then, in what `Process::started` counts.
fn start_later_since(folders: &Folders, started: u64) -> (Running, Arc<AtomicU64>) {
    let later = Arc::new(AtomicU64::new(0));
    let its = Arc::clone(&later);
    let start = tokio::time::Instant::now();
    let node = start_with(folders, move |node| {
        node.settled_after(Duration::ZERO, Duration::ZERO)
            .since(started)
            .hook_clock(move || start + Duration::from_secs(its.load(Ordering::Relaxed)))
    });
    (node, later)
}

type Claim = tokio::task::JoinHandle<Reply>;

fn claims_at_once(mut server: Client, why: Unwoken) -> Claim {
    tokio::spawn(async move {
        let request = Request::NothingWakes(why);
        server.ask(&request).await.unwrap()
    })
}

/// The server of the one session here says that nothing wakes it, twice: the one that the node hears first is
/// replaced, and then it has the other one.
async fn claims(node: &Running, why: Unwoken) -> Claim {
    let mut one = claims_at_once(node.client().await, why);
    let mut other = claims_at_once(node.client().await, why);
    let (replaced, stands) = in_time(async {
        tokio::select! {
            replaced = &mut one => (replaced, other),
            replaced = &mut other => (replaced, one),
        }
    })
    .await;
    assert_eq!(replaced.unwrap(), Reply::Replaced);
    stands
}

async fn unwoken(node: &Running) -> Vec<(String, Unwoken)> {
    let mut user = node.client().await;
    match user.ask(&Request::Unwoken).await.unwrap() {
        Reply::Unwoken(all) => {
            let all = all.into_iter();
            all.map(|(name, why)| (name.to_string(), why)).collect()
        }
        other => panic!("{other:?}"),
    }
}

fn no_hook(name: &str) -> Vec<(String, Unwoken)> {
    vec![(name.into(), Unwoken::NoHook)]
}

/// Whatever a hook says to the node, it runs.
fn reports() -> [Request; 6] {
    [
        Request::Unread {
            session: session(),
            conversation: None,
        },
        Request::Titled {
            session: session(),
            title: "web".into(),
        },
        Request::Wait {
            session: session(),
            conversation: None,
            says_heard: true,
        },
        Request::Runs { session: session() },
        Request::InConversation {
            session: session(),
            conversation: "1".into(),
        },
        Request::Called {
            session: session(),
            conversation: "1".into(),
            title: "web".into(),
        },
    ]
}

/// From a hook that then goes.
async fn reports_once(node: &Running, report: &Request) {
    let mut hook = node.client().await;
    let _ = timeout(Duration::from_millis(100), hook.ask(report)).await;
}

#[tokio::test]
async fn a_session_in_which_no_hook_reports_for_a_minute_is_one_that_nothing_wakes() {
    for report in reports() {
        let root = tempfile::tempdir().unwrap();
        let (node, later) = start_later(&folders(&root));
        let _web = node.session("/src/web").await;
        let claim = claims(&node, Unwoken::NoHook).await;
        later.store(59, Ordering::Relaxed);
        assert_eq!(unwoken(&node).await, []);
        later.store(60, Ordering::Relaxed);
        assert_eq!(unwoken(&node).await, no_hook("web"));
        // What an older session or machine reads stays as it was.
        let mut user = node.client().await;
        let Reply::Status(status) = user.ask(&Request::Status).await.unwrap() else {
            panic!("no status");
        };
        assert_eq!(status.mailboxes[0].1, Presence::Running);
        // Late, but it came: they run.
        later.store(61, Ordering::Relaxed);
        reports_once(&node, &report).await;
        assert_eq!(in_time(claim).await.unwrap(), Reply::Noted, "{report:?}");
        assert_eq!(unwoken(&node).await, [], "{report:?}");
    }
}

#[tokio::test]
async fn a_hook_that_reports_within_the_minute_speaks_for_its_session_for_good() {
    for report in reports() {
        let root = tempfile::tempdir().unwrap();
        let (node, later) = start_later(&folders(&root));
        let (web, _) = node.session("/src/web").await;
        let claim = claims(&node, Unwoken::NoHook).await;
        later.store(59, Ordering::Relaxed);
        reports_once(&node, &report).await;
        assert_eq!(in_time(claim).await.unwrap(), Reply::Noted, "{report:?}");
        later.store(1000, Ordering::Relaxed);
        assert_eq!(unwoken(&node).await, [], "{report:?}");
        // The agent program starts its server again: the node still knows.
        drop(web);
        stands(&node, "web", Presence::Away).await;
        let (_web, name) = node.session("/src/web").await;
        assert_eq!(name.as_str(), "web");
        let claim = claims_at_once(node.client().await, Unwoken::NoHook);
        assert_eq!(in_time(claim).await.unwrap(), Reply::Noted, "{report:?}");
        later.store(2000, Ordering::Relaxed);
        assert_eq!(unwoken(&node).await, [], "{report:?}");
    }
}

/// Its hooks may have reported to the node before this one, and in a long turn none does. So bark says nothing,
/// also of one that started in the same moment.
#[tokio::test]
async fn a_node_does_not_judge_the_hooks_of_a_session_that_is_older_than_itself() {
    let session = Process::with(session()).unwrap().started;
    for (node_started, expected) in [
        (session - 1, no_hook("web")),
        (session, vec![]),
        (session + 1, vec![]),
    ] {
        let root = tempfile::tempdir().unwrap();
        let (node, later) = start_later_since(&folders(&root), node_started);
        let _web = node.session("/src/web").await;
        let claim = claims(&node, Unwoken::NoHook).await;
        later.store(1000, Ordering::Relaxed);
        assert_eq!(unwoken(&node).await, expected);
        // What an extension says needs no hook.
        drop(claim);
        let _claim = claims(&node, Unwoken::Extension).await;
        let expected = [("web".to_owned(), Unwoken::Extension)];
        assert_eq!(unwoken(&node).await, expected);
    }
}

/// The node reads by itself when it started.
#[tokio::test]
async fn a_node_knows_that_it_is_younger_than_what_started_it() {
    let root = tempfile::tempdir().unwrap();
    let later = Arc::new(AtomicU64::new(0));
    let its = Arc::clone(&later);
    let start = tokio::time::Instant::now();
    let node = start_with(&folders(&root), move |node| {
        node.hook_clock(move || start + Duration::from_secs(its.load(Ordering::Relaxed)))
    });
    let _web = node.session("/src/web").await;
    let _claim = claims(&node, Unwoken::NoHook).await;
    later.store(1000, Ordering::Relaxed);
    assert_eq!(unwoken(&node).await, []);
}

/// Usually the first hook is there before the server.
#[tokio::test]
async fn a_hook_that_came_before_the_session_counts() {
    let root = tempfile::tempdir().unwrap();
    let (node, later) = start_later(&folders(&root));
    reports_once(&node, &reports()[2]).await;
    let (_web, _) = node.session("/src/web").await;
    let claim = claims_at_once(node.client().await, Unwoken::NoHook);
    assert_eq!(in_time(claim).await.unwrap(), Reply::Noted);
    later.store(61, Ordering::Relaxed);
    assert_eq!(unwoken(&node).await, []);
}

/// The process that it names is not the one of this session, or did not start it.
#[tokio::test]
async fn the_hook_of_another_process_says_nothing_about_a_session() {
    let root = tempfile::tempdir().unwrap();
    let (node, later) = start_later(&folders(&root));
    let _web = node.session("/src/web").await;
    let _claim = claims(&node, Unwoken::NoHook).await;
    let itself = std::process::id().cast_signed();
    reports_once(
        &node,
        &Request::Unread {
            session: itself,
            conversation: None,
        },
    )
    .await;
    later.store(61, Ordering::Relaxed);
    assert_eq!(unwoken(&node).await, no_hook("web"));
}

/// The extension has said no: there is nothing to wait for, and only one that waits for mail changes that.
#[tokio::test]
async fn a_session_that_its_extension_does_not_wake_is_one_at_once() {
    let root = tempfile::tempdir().unwrap();
    let node = start(&folders(&root));
    let _web = node.session("/src/web").await;
    let claim = claims(&node, Unwoken::Extension).await;
    let expected = [("web".to_owned(), Unwoken::Extension)];
    assert_eq!(unwoken(&node).await, expected);
    for report in [&reports()[0], &reports()[1], &reports()[3]] {
        reports_once(&node, report).await;
        assert_eq!(unwoken(&node).await, expected, "{report:?}");
    }
    assert!(!claim.is_finished());
    reports_once(&node, &reports()[2]).await;
    assert_eq!(in_time(claim).await.unwrap(), Reply::Noted);
    assert_eq!(unwoken(&node).await, []);
}

/// The server says both when hooks wake its agent program and its user has turned that off. Neither is asked to say it
/// again, and the user reads the one that is certain.
#[tokio::test]
async fn both_reasons_stand_beside_each_other() {
    let root = tempfile::tempdir().unwrap();
    let (node, later) = start_later(&folders(&root));
    let _web = node.session("/src/web").await;
    let no_hook = claims(&node, Unwoken::NoHook).await;
    let extension = claims(&node, Unwoken::Extension).await;
    let expected = [("web".to_owned(), Unwoken::Extension)];
    for time in [0, 61] {
        later.store(time, Ordering::Relaxed);
        assert_eq!(unwoken(&node).await, expected);
    }
    assert!(!no_hook.is_finished() && !extension.is_finished());
    // One that waits answers both.
    reports_once(&node, &reports()[2]).await;
    for claim in [no_hook, extension] {
        assert_eq!(in_time(claim).await.unwrap(), Reply::Noted);
    }
    assert_eq!(unwoken(&node).await, []);
}

/// It neither takes the place of the one that waits, nor takes the news from it.
#[tokio::test]
async fn one_that_only_says_that_it_runs_is_told_nothing() {
    let root = tempfile::tempdir().unwrap();
    let node = start(&folders(&root));
    let (mut api, _) = node.session("/src/api").await;
    let _web = node.session("/src/web").await;
    let runs = Request::Runs { session: session() };
    send(&mut api, "web", "1", None).await;
    let said = node.client().await.ask(&runs).await.unwrap();
    assert_eq!(said, Reply::Noted);
    let (mut hook, heard) = holds(&node).await;
    assert_eq!(heard, mail(&[("api", 1)]));
    assert_eq!(hook.ask(&Request::Heard).await.unwrap(), Reply::Noted);
    let mut hook = node.client().await;
    let waits = tokio::spawn(async move { hook.ask(&reports()[2]).await });
    stands(&node, "web", Presence::Listening).await;
    let said = node.client().await.ask(&runs).await.unwrap();
    assert_eq!(said, Reply::Noted);
    assert!(!waits.is_finished());
    // Of a process that did not start it, it says nothing.
    let itself = std::process::id().cast_signed();
    let other = Request::Runs { session: itself };
    let said = node.client().await.ask(&other).await.unwrap();
    assert!(matches!(said, Reply::Failed(_)), "{said:?}");
}

fn gives_up(mut one: Client, session: i32) -> Claim {
    tokio::spawn(async move { one.ask(&Request::GaveUp { session }).await.unwrap() })
}

/// What waited like a hook says so of the session that started it, and is told of no mail.
#[tokio::test]
async fn one_that_gave_up_says_so_until_another_one_waits() {
    let root = tempfile::tempdir().unwrap();
    let node = start(&folders(&root));
    let (mut api, _) = node.session("/src/api").await;
    let itself = std::process::id().cast_signed();
    // This one runs, but has not started who says so.
    let said = in_time(gives_up(node.client().await, itself)).await;
    let why = "the session that it names did not start it";
    assert_eq!(said.unwrap(), Reply::Failed(why.into()));
    let _web = node.session("/src/web").await;
    send(&mut api, "web", "1", None).await;
    let gave_up = gives_up(node.client().await, session());
    let until = Instant::now() + DEADLINE;
    while unwoken(&node).await != [("web".to_owned(), Unwoken::Extension)] {
        assert!(Instant::now() < until, "nobody hears it");
    }
    assert!(!gave_up.is_finished());
    let (_hook, heard) = holds(&node).await;
    assert_eq!(heard, mail(&[("api", 1)]));
    assert_eq!(in_time(gave_up).await.unwrap(), Reply::Noted);
    assert_eq!(unwoken(&node).await, []);
}

#[tokio::test]
async fn one_that_gave_up_before_its_session_has_a_mailbox_hears_so() {
    let root = tempfile::tempdir().unwrap();
    let node = start(&folders(&root));
    let gave_up = Request::GaveUp { session: session() };
    let said = in_time(node.client().await.ask(&gave_up)).await.unwrap();
    assert!(matches!(said, Reply::Failed(_)), "{said:?}");
}

/// It is the word of a server that is there. An older one says nothing, and then the node does not guess.
#[tokio::test]
async fn it_holds_as_long_as_the_server_and_its_session_are_there() {
    let root = tempfile::tempdir().unwrap();
    let folders = folders(&root);
    let (node, later) = start_later(&folders);
    // Nobody has a session here.
    let nobody = claims_at_once(node.client().await, Unwoken::NoHook);
    assert!(matches!(in_time(nobody).await.unwrap(), Reply::Failed(_)));
    let (mut web, _) = node.session("/src/web").await;
    later.store(61, Ordering::Relaxed);
    assert_eq!(unwoken(&node).await, [], "an older server");

    let claim = claims(&node, Unwoken::NoHook).await;
    later.store(122, Ordering::Relaxed);
    assert_eq!(unwoken(&node).await, no_hook("web"));
    // With its name of now.
    web.ask(&Request::Rename("api".parse().unwrap()))
        .await
        .unwrap();
    assert_eq!(unwoken(&node).await, no_hook("api"));
    claim.abort();
    let until = Instant::now() + DEADLINE;
    while !unwoken(&node).await.is_empty() {
        assert!(Instant::now() < until, "it outlives its server");
    }

    // With the session, its connection ends, so that the server says it again for the next one.
    let claim = claims(&node, Unwoken::Extension).await;
    drop(web);
    assert!(in_time(claim).await.is_err(), "it has an answer");
    assert_eq!(unwoken(&node).await, []);
}

/// Then a message wakes it, whatever was said.
#[tokio::test]
async fn a_session_that_waits_for_mail_is_none_that_nothing_wakes() {
    let root = tempfile::tempdir().unwrap();
    let node = start(&folders(&root));
    let _web = node.session("/src/web").await;
    let _claim = claims(&node, Unwoken::Extension).await;
    let _waits = asks(&node, "web", node.client().await).await;
    assert_eq!(unwoken(&node).await, []);
}

#[tokio::test]
async fn a_test_of_waking_says_why_nothing_wakes_the_session() {
    for (why, says) in [
        (
            Unwoken::NoHook,
            "nothing wakes web: no hook of bark has reported in that session. What to do: \
            https://github.com/slothyrulez/bark/blob/main/docs/troubleshooting.md#nothing-wakes-my-session",
        ),
        (Unwoken::Extension, "the extension for its agent program"),
    ] {
        let root = tempfile::tempdir().unwrap();
        let (node, later) = start_later(&folders(&root));
        let _web = node.session("/src/web").await;
        let _claim = claims(&node, why).await;
        later.store(61, Ordering::Relaxed);
        let mut user = node.client().await;
        let test = Request::Test("web".parse().unwrap());
        match user.ask(&test).await.unwrap() {
            Reply::Rejected(said) => assert!(said.contains(says), "{said}"),
            other => panic!("{other:?}"),
        }
    }
}

/// Antigravity's hook names it before it asks. So its first prompt there hears of what was listed before. What is too long for a
/// conversation, or empty, is none, and the session stays in the one that it has.
#[tokio::test]
async fn a_conversation_that_a_hook_names_at_a_prompt_is_reminded_there() {
    let root = tempfile::tempdir().unwrap();
    let node = start(&folders(&root));
    let (mut api, _) = node.session("/src/api").await;
    let mut web = node.client().await;
    resume(&mut web, "/src/web", "1").await;
    send(&mut api, "web", "1", None).await;
    assert_eq!(inbox(&mut web).await.len(), 1);
    let (longest, too_long) = ("x".repeat(100), "x".repeat(101));
    for (conversation, listed) in [
        ("1", 1),
        ("1", 0),
        ("2", 1),
        ("2", 0),
        ("", 0),
        (&too_long, 0),
        (&longest, 1),
        ("1", 0),
        ("2", 0),
    ] {
        let said = at_prompt_in(&node, conversation).await;
        assert_eq!(said, listed_before(listed), "{conversation}");
    }
}

/// As Antigravity's hook asks at a prompt.
async fn at_prompt_in(node: &Running, conversation: &str) -> Reply {
    let is_in = Request::InConversation {
        session: session(),
        conversation: conversation.into(),
    };
    assert_eq!(node.client().await.ask(&is_in).await.unwrap(), Reply::Noted);
    at_prompt(node).await
}

/// A window goes back and forth between them. Said at every prompt, it would teach both agents to skip what bark says.
#[tokio::test]
async fn two_conversations_that_take_turns_are_reminded_every_ten_minutes_each() {
    let root = tempfile::tempdir().unwrap();
    let (node, later) = start_later(&folders(&root));
    let (mut api, _) = node.session("/src/api").await;
    let mut web = node.client().await;
    resume(&mut web, "/src/web", "1").await;
    send(&mut api, "web", "1", None).await;
    assert_eq!(inbox(&mut web).await.len(), 1);
    let says = async |minutes: u64, expected: [usize; 2]| {
        later.store(minutes * 60, Ordering::Relaxed);
        for (conversation, listed) in ["1", "2"].into_iter().zip(expected) {
            let said = at_prompt_in(&node, conversation).await;
            assert_eq!(said, listed_before(listed), "{conversation}, {minutes}");
        }
    };
    says(0, [1, 1]).await;
    says(9, [0, 0]).await;
    says(10, [1, 1]).await;
    // Whichever listed it, neither may have seen that.
    assert_eq!(inbox(&mut web).await.len(), 1);
    says(15, [1, 1]).await;
    says(16, [0, 0]).await;
    // What is new is said to both, and what was listed goes along.
    send(&mut api, "web", "2", None).await;
    for conversation in ["1", "2", "1", "2"] {
        let both = Reply::Unread(Unread {
            from: vec![("api".into(), 1)],
            listed: 1,
            ..Unread::default()
        });
        assert_eq!(at_prompt_in(&node, conversation).await, both);
    }
}

/// How many programs there are to be below this one.
const BELOW: &str = "BARK_TEST_BELOW";

/// Stands for an agent program, for the `session` that it starts, or for the server of that. The system says who started
/// whom, so none of them can be the test itself.
#[test]
#[ignore = "a program for the tests below"]
fn program_of_a_session() {
    let below = std::env::var(BELOW).expect("only the tests below start this");
    let below: u32 = below.parse().unwrap();
    #[cfg(target_os = "linux")]
    if below == AGENT && std::env::var_os(ADOPTS).is_some() {
        let own = rustix::process::getpid();
        rustix::process::set_child_subreaper(Some(own)).unwrap();
    }
    println!("\npid {}", std::process::id());
    if below > 0 {
        let mut next = this_program("program_of_a_session");
        let mut next = next.env(BELOW, (below - 1).to_string()).spawn().unwrap();
        next.wait().unwrap();
        if below == AGENT {
            // The agent program runs on. The test ends it.
            std::thread::sleep(2 * LIMIT);
        }
        return;
    }
    let mut node = None;
    for request in io::stdin().lines() {
        let new = || {
            let socket = std::env::var(SOCKET).unwrap();
            BufReader::new(std::os::unix::net::UnixStream::connect(socket).unwrap())
        };
        let connection = node.get_or_insert_with(new);
        // It may be closed already.
        let _ = writeln!(connection.get_mut(), "{}", request.unwrap());
        let mut answer = String::new();
        if !matches!(connection.read_line(&mut answer), Ok(1..)) {
            node = None;
            answer = "none".into();
        }
        println!("\nanswer {}", answer.trim_end());
    }
}

fn this_program(test: &str) -> Command {
    let mut program = Command::new(std::env::current_exe().unwrap());
    program.args(["--exact", test, "--ignored", "--nocapture"]);
    program
}

/// The programs of one session, started by the test or by an agent program of its own.
struct Programs {
    first: std::process::Child,
    input: Option<std::process::ChildStdin>,
    output: std::io::Lines<BufReader<std::process::ChildStdout>>,
    /// Who was started first is the first.
    all: Vec<Process>,
}

const SESSION: u32 = 1;
const AGENT: u32 = 2;
/// The agent program gets what those below it leave behind.
#[cfg(target_os = "linux")]
const ADOPTS: &str = "BARK_TEST_ADOPTS";

fn programs(node: &Running, below: u32) -> Programs {
    programs_of(node, below, this_program("program_of_a_session"))
}

fn programs_of(node: &Running, below: u32, mut first: Command) -> Programs {
    first.env(BELOW, below.to_string());
    first.env(SOCKET, node.folders.socket());
    first.stdin(Stdio::piped()).stdout(Stdio::piped());
    let mut first = first.spawn().unwrap();
    let output = BufReader::new(first.stdout.take().unwrap()).lines();
    let mut programs = Programs {
        input: first.stdin.take(),
        first,
        output,
        all: Vec::new(),
    };
    for _ in 0..=below {
        let pid = programs.says("pid ").parse().unwrap();
        programs.all.push(Process::with(pid).unwrap());
    }
    programs
}

impl Programs {
    fn says(&mut self, what: &str) -> String {
        let mut lines = self.output.by_ref().map(Result::unwrap);
        let its = lines.find_map(|line| line.strip_prefix(what).map(str::to_owned));
        its.expect("it ended")
    }

    /// As the server noted them at its start.
    fn noted(&self, of_session: Option<Process>) -> Starters {
        Starters {
            server: self.server(),
            of_server: self.session(),
            of_session,
        }
    }

    /// `None` if the node has closed the connection instead. The next request goes over another one.
    fn ask(&mut self, request: &Request) -> Option<Reply> {
        let mut request = request.clone();
        if let Request::Enter {
            starters: Some(its),
            ..
        } = &mut request
            && its.server == this_test()
        {
            let above = self.all.iter().rev().nth(2).copied();
            *its = self.noted(its.of_session.map(|test| above.unwrap_or(test)));
        }
        let request = serde_json::to_string(&request).unwrap();
        writeln!(self.input.as_mut().unwrap(), "{request}").unwrap();
        let answer = self.says("answer ");
        (answer != "none").then(|| serde_json::from_str(&answer).unwrap())
    }

    fn enters(&mut self, request: &Request) -> String {
        match self.ask(request) {
            Some(Reply::Entered(name)) => name.to_string(),
            other => panic!("{other:?}"),
        }
    }

    fn listed(&mut self) -> Vec<String> {
        match self.ask(&Request::Inbox { after: 0 }) {
            Some(Reply::Inbox { page, .. }) => texts(&page.messages)
                .into_iter()
                .map(str::to_owned)
                .collect(),
            other => panic!("{other:?}"),
        }
    }

    fn server(&self) -> Process {
        self.all[self.all.len() - 1]
    }

    fn session(&self) -> Process {
        self.all[self.all.len() - 2]
    }

    /// Kills it, and waits until the system says that it has ended.
    fn kill(&mut self, which: Process) {
        let pid = rustix::process::Pid::from_raw(which.pid).unwrap();
        rustix::process::kill_process(pid, rustix::process::Signal::KILL).unwrap();
        if which == self.all[0] {
            self.first.wait().unwrap();
        }
        poll_until("its end", || which.has_ended());
    }
}

/// The server ends with its input, and the session with that.
impl Drop for Programs {
    fn drop(&mut self) {
        drop(self.input.take());
        if self.all.len() > 2 {
            let _ = self.first.kill();
        }
        let _ = self.first.wait();
    }
}

/// It comes for the first time, for this conversation.
fn for_conversation(conversation: &str) -> Request {
    enter_for("/src/web", None, conversation, true)
}

/// The extension of an agent program closes the last one, and does not wait for its end.
#[tokio::test]
async fn the_next_session_of_the_same_agent_program_gets_the_mailbox_while_the_last_one_runs() {
    let root = tempfile::tempdir().unwrap();
    let node = start(&folders(&root));
    let (mut api, _) = node.session("/src/api").await;
    let mut last = programs(&node, SESSION);
    assert_eq!(last.enters(&for_conversation("1")), "web");
    send(&mut api, "web", "for the conversation", None).await;
    let mut next = programs(&node, SESSION);
    assert_eq!(next.enters(&for_conversation("1")), "web");
    assert_eq!(next.listed(), ["for the conversation"]);
    assert_eq!(others(&mut api).await, ["web"]);
    assert_eq!(presence(&mut api, "web").await, Presence::Running);
    send(&mut api, "web", "one more", None).await;
    assert_eq!(next.listed(), ["for the conversation", "one more"]);
    assert!(last.session().runs() && last.server().runs());
}

#[tokio::test]
async fn a_session_gets_the_mailbox_of_one_whose_agent_program_has_ended() {
    let root = tempfile::tempdir().unwrap();
    let node = start(&folders(&root));
    let mut last = programs(&node, AGENT);
    assert_eq!(last.enters(&for_conversation("1")), "web");
    last.kill(last.all[0]);
    let mut next = programs(&node, SESSION);
    assert_eq!(next.enters(&for_conversation("1")), "web");
    assert!(last.session().runs() && last.server().runs());
}

#[tokio::test]
async fn a_session_gets_the_mailbox_of_one_that_has_ended_while_its_server_runs_on() {
    let root = tempfile::tempdir().unwrap();
    let node = start(&folders(&root));
    let mut last = programs(&node, AGENT);
    assert_eq!(last.enters(&for_conversation("1")), "web");
    last.kill(last.session());
    let mut next = programs(&node, SESSION);
    assert_eq!(next.enters(&for_conversation("1")), "web");
    assert!(last.all[0].runs() && last.server().runs());
}

/// After a start of the node the last one may not be back yet, or it is, and its agent program has ended meanwhile, or only its
/// session.
#[tokio::test]
async fn a_mailbox_remembers_who_started_its_session() {
    const PROGRAM: usize = 0;
    const ITS_SESSION: usize = 1;
    for (is_back, ends) in [(false, PROGRAM), (true, PROGRAM), (true, ITS_SESSION)] {
        let root = tempfile::tempdir().unwrap();
        let folders = folders(&root);
        let node = start(&folders);
        let mut last = programs(&node, AGENT);
        assert_eq!(last.enters(&for_conversation("1")), "web");
        node.stop();
        let node = start(&folders);
        last.kill(last.all[ends]);
        if is_back {
            assert_eq!(last.ask(&Request::Who), None, "that node has ended");
            assert_eq!(last.enters(&with_before("web")), "web");
        }
        let mut next = programs(&node, SESSION);
        let its = next.enters(&for_conversation("1"));
        assert_eq!(its, "web", "{is_back} {ends}");
        assert!(last.server().runs());
        assert_eq!(last.session().runs(), ends == PROGRAM);
    }
}

/// On Linux any program can ask for what those below it leave behind, and the node cannot see that it did.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_server_that_was_adopted_by_a_program_that_runs_on_has_the_mailbox_only_until_its_own_end()
 {
    for stands_for_it in [true, false] {
        let root = tempfile::tempdir().unwrap();
        let node = start(&folders(&root));
        let mut agent = this_program("program_of_a_session");
        agent.env(ADOPTS, "true");
        let mut last = programs_of(&node, AGENT, agent);
        let server = last.server();
        last.kill(last.session());
        poll_until("the agent program has adopted it", || {
            Process::parent(server.pid) == Some(last.all[0])
        });
        let enter = enter_for("/src/web", None, "1", stands_for_it);
        assert_eq!(last.enters(&enter), "web");
        drop(last.input.take());
        poll_until("the end of the server", || server.has_ended());
        let mut next = programs(&node, SESSION);
        assert_eq!(next.enters(&enter), "web", "{stands_for_it}");
        assert!(last.all[0].runs());
    }
}

/// The node was silent meanwhile. By then the system is the parent of that session, and it never ends.
#[tokio::test]
async fn a_session_gets_the_mailbox_of_one_whose_agent_program_ended_before_the_node_heard_of_it() {
    let root = tempfile::tempdir().unwrap();
    let node = start(&folders(&root));
    let mut last = programs(&node, AGENT);
    last.kill(last.all[0]);
    assert_eq!(last.enters(&for_conversation("1")), "web");
    let mut next = programs(&node, SESSION);
    assert_eq!(next.enters(&for_conversation("1")), "web");
    assert!(last.session().runs() && last.server().runs());
}

/// So it is when a call is under way: the server lives on for a moment.
#[tokio::test]
async fn a_server_whose_session_ended_before_the_node_heard_of_it_has_the_mailbox_only_until_its_own_end()
 {
    for stands_for_it in [true, false] {
        let root = tempfile::tempdir().unwrap();
        let node = start(&folders(&root));
        // It is there already, and was started before that server.
        let mut next = programs(&node, SESSION);
        let mut last = programs(&node, AGENT);
        let enter = enter_for("/src/web", None, "1", stands_for_it);
        last.kill(last.session());
        assert_eq!(last.enters(&enter), "web");
        let own = if stands_for_it { "web" } else { "web-2" };
        assert_eq!(next.enters(&enter), own);
        assert!(last.server().runs());
        let server = last.server();
        drop(last.input.take());
        poll_until("the end of the server", || server.has_ended());
        drop(next);
        let mut one_more = programs(&node, SESSION);
        assert_eq!(one_more.enters(&enter), "web");
    }
}

/// Something between the two may have started it and ended, as a script that puts it into the background. Its session lives.
#[tokio::test]
async fn a_server_whose_starter_has_ended_keeps_its_mailbox() {
    for stands_for_it in [true, false] {
        let root = tempfile::tempdir().unwrap();
        let folders = folders(&root);
        let node = start(&folders);
        let mut its = programs(&node, AGENT);
        its.kill(its.session());
        let enters = |before| enter_for("/src/web", before, "1", stands_for_it);
        assert_eq!(its.enters(&enters(None)), "web");
        node.stop();
        let node = start(&folders);
        assert_eq!(its.ask(&Request::Who), None, "that node has ended");
        assert_eq!(its.enters(&enters(Some("web"))), "web");
        let mut other = programs(&node, SESSION);
        assert_eq!(
            other.enters(&enter_for("/src/web", None, "2", true)),
            "web-2"
        );
        assert!(its.listed().is_empty(), "it is still there");
    }
}

fn says(mut enter: Request, its: Option<Starters>) -> Request {
    let Request::Enter { starters, .. } = &mut enter else {
        panic!("it does not enter");
    };
    *starters = its;
    enter
}

/// What it says of the others may be true only where it is, as in a container. An older one says nothing. What the system says
/// counts then, and it does not stand for its conversation.
#[tokio::test]
async fn what_a_server_says_counts_only_if_it_names_itself_as_the_node_sees_it() {
    let root = tempfile::tempdir().unwrap();
    let node = start(&folders(&root));
    let server = Process {
        pid: 2,
        ..this_test()
    };
    let elsewhere = Starters {
        server,
        of_server: Process::ENDED,
        of_session: Some(Process::ENDED),
    };
    for (conversation, its) in [("1", None), ("2", Some(elsewhere))] {
        let mut last = programs(&node, AGENT);
        let own = last.enters(&says(for_conversation(conversation), its));
        let mut next = programs(&node, AGENT);
        assert_ne!(next.enters(&for_conversation(conversation)), own);
        assert!(last.listed().is_empty(), "it is still there");
    }
}

/// Who says that its starter has ended can only lose its own mailbox by that. A pid that is in use again is another process.
/// Of a starter that runs the system knows better.
#[tokio::test]
async fn what_a_session_says_of_its_starter_counts_only_against_it() {
    for (who, its) in [
        ("the last one says that its own has ended", "web"),
        ("the next one says that its own has ended", "web-2"),
        ("the next one names that of the last one", "web-2"),
    ] {
        let root = tempfile::tempdir().unwrap();
        let node = start(&folders(&root));
        let (mut last, mut next) = (programs(&node, AGENT), programs(&node, AGENT));
        let truth = for_conversation("1");
        let names = |of: &Programs, starter| says(truth.clone(), Some(of.noted(Some(starter))));
        let ended = |of: &Programs| Process {
            started: of.all[0].started - 1,
            ..of.all[0]
        };
        let (one, two) = match who {
            "the last one says that its own has ended" => {
                (names(&last, ended(&last)), truth.clone())
            }
            "the next one says that its own has ended" => {
                (truth.clone(), names(&next, ended(&next)))
            }
            _ => (truth.clone(), names(&next, last.all[0])),
        };
        assert_eq!(last.enters(&one), "web");
        assert_eq!(next.enters(&two), its, "{who}");
    }
}

/// Of one that has lost what started it before it could look. That counts as ended with its first thread, and is the parent
/// until the last one has ended.
fn adopted(orphan: Process) -> Process {
    let by = poll_for("somebody has adopted it", || Process::parent(orphan.pid));
    assert!(
        by.adopts(),
        "this test does not know who adopts here: {by:?}"
    );
    by
}

/// Started by a script that ends at once, or its session was killed in the first moment. Who adopts it never ends.
#[tokio::test]
async fn a_server_that_was_adopted_before_it_looked_has_the_mailbox_only_until_its_own_end() {
    for stands_for_it in [false, true] {
        let root = tempfile::tempdir().unwrap();
        let node = start(&folders(&root));
        let mut last = programs(&node, AGENT);
        last.kill(last.session());
        let server = last.server();
        let its = Starters {
            of_server: adopted(server),
            ..last.noted(stands_for_it.then_some(last.all[0]))
        };
        let enter = says(for_conversation("1"), Some(its));
        assert_eq!(last.enters(&enter), "web");
        let mut next = programs(&node, SESSION);
        let own = if stands_for_it { "web" } else { "web-2" };
        assert_eq!(next.enters(&for_conversation("1")), own);
        drop(next);
        drop(last.input.take());
        poll_until("the end of the server", || server.has_ended());
        let mut one_more = programs(&node, SESSION);
        assert_eq!(one_more.enters(&for_conversation("1")), "web");
    }
}

/// An older one says nothing. Without this all of them would be servers of one session.
#[tokio::test]
async fn adopted_servers_have_a_mailbox_each() {
    let root = tempfile::tempdir().unwrap();
    let node = start(&folders(&root));
    let mut api = node.client().await;
    enter(&mut api, "/src/api", None).await;
    let mut one = programs(&node, AGENT);
    one.kill(one.session());
    adopted(one.server());
    assert_eq!(one.enters(&says(for_conversation("1"), None)), "web");
    send(&mut api, "web", "for conversation 1", None).await;
    drop(one.input.take());
    poll_until("the end of the server", || one.server().has_ended());
    let mut two = programs(&node, AGENT);
    two.kill(two.session());
    adopted(two.server());
    assert_eq!(two.enters(&says(for_conversation("2"), None)), "web-2");
    assert!(two.listed().is_empty());
}

/// It has nothing true to say of its starter then. The system does not start two sessions of a conversation either.
#[tokio::test]
async fn a_session_that_was_adopted_before_it_looked_gives_way_to_the_next_one() {
    let root = tempfile::tempdir().unwrap();
    let node = start(&folders(&root));
    let mut last = programs(&node, AGENT);
    last.kill(last.all[0]);
    let its = last.noted(Some(adopted(last.session())));
    assert_eq!(last.enters(&says(for_conversation("1"), Some(its))), "web");
    let mut next = programs(&node, SESSION);
    assert_eq!(next.enters(&for_conversation("1")), "web");
    assert!(last.session().runs() && last.server().runs());
}

/// An older node took who adopts for the session, which never ends. If its server still runs, that is who has the mailbox.
#[tokio::test]
async fn a_mailbox_that_was_left_to_the_system_is_that_of_its_server() {
    let first = Process::with(1).unwrap();
    for (server, own) in [(Process::ENDED, "web"), (this_test(), "web-2")] {
        let root = tempfile::tempdir().unwrap();
        let folders = folders(&root);
        start(&folders).stop();
        let mut store = store(&folders).await;
        let its = Holder {
            session: first,
            server: Some(server),
            parent: None,
        };
        let comer = Comer {
            process: Some(&its.stored()),
            conversation: Some("1"),
            ..Comer::default()
        };
        let name = store.enter_as(Path::new("/src/web"), &comer).await;
        assert_eq!(name.unwrap().as_str(), "web");
        store.close().await.unwrap();
        let node = start(&folders);
        let mut next = programs(&node, SESSION);
        assert_eq!(next.enters(&for_conversation("1")), own);
    }
}

/// What it said first stays.
#[tokio::test]
async fn a_session_that_says_later_that_its_starter_has_ended_keeps_its_mailbox() {
    let root = tempfile::tempdir().unwrap();
    let folders = folders(&root);
    let node = start(&folders);
    let mut last = programs(&node, AGENT);
    assert_eq!(last.enters(&for_conversation("1")), "web");
    node.stop();
    let node = start(&folders);
    assert_eq!(last.ask(&Request::Who), None, "that node has ended");
    let its = last.noted(Some(Process::ENDED));
    assert_eq!(last.enters(&says(with_before("web"), Some(its))), "web");
    let mut other = programs(&node, AGENT);
    assert_eq!(other.enters(&for_conversation("1")), "web-2");
    assert!(last.listed().is_empty(), "it is still there");
}

/// It had this mailbox.
fn with_before(name: &str) -> Request {
    enter_for("/src/web", Some(name), "1", true)
}

/// Both run, and nobody has closed one of them.
#[tokio::test]
async fn a_session_of_another_agent_program_gets_a_mailbox_of_its_own() {
    let root = tempfile::tempdir().unwrap();
    let node = start(&folders(&root));
    let (mut api, _) = node.session("/src/api").await;
    let (mut one, mut two) = (programs(&node, AGENT), programs(&node, AGENT));
    assert_eq!(one.enters(&for_conversation("1")), "web");
    assert_eq!(two.enters(&for_conversation("1")), "web-2");
    send(&mut api, "web", "for the first", None).await;
    assert_eq!(one.listed(), ["for the first"]);
    assert!(two.listed().is_empty());
}

/// Somebody goes on with the same conversation twice in one shell.
#[tokio::test]
async fn only_one_that_stands_for_a_conversation_takes_a_mailbox_over() {
    for says in [[false, true], [true, false], [false, false]] {
        let root = tempfile::tempdir().unwrap();
        let node = start(&folders(&root));
        let [one, two] = says.map(|says| enter_for("/src/web", None, "1", says));
        let mut last = programs(&node, SESSION);
        assert_eq!(last.enters(&one), "web");
        let mut next = programs(&node, SESSION);
        assert_eq!(next.enters(&two), "web-2", "{says:?}");
        assert!(last.listed().is_empty(), "it is still there");
    }
}

/// So the two cannot take it in turns.
#[tokio::test]
async fn one_that_lost_its_mailbox_does_not_take_it_back() {
    let root = tempfile::tempdir().unwrap();
    let node = start(&folders(&root));
    let (mut api, _) = node.session("/src/api").await;
    let mut last = programs(&node, SESSION);
    assert_eq!(last.enters(&for_conversation("1")), "web");
    let mut next = programs(&node, SESSION);
    assert_eq!(next.enters(&for_conversation("1")), "web");
    assert_eq!(last.ask(&Request::Who), None);
    assert_eq!(last.enters(&with_before("web")), "web-2");
    send(&mut api, "web", "for the next one", None).await;
    assert_eq!(next.listed(), ["for the next one"]);
    assert!(last.listed().is_empty());
}

/// Of two that were started in the same second a Mac does not say which one was first. This one comes back, so it is not new.
#[tokio::test]
async fn a_session_that_had_a_mailbox_does_not_take_that_of_another_one() {
    let root = tempfile::tempdir().unwrap();
    let node = start(&folders(&root));
    let mut last = programs(&node, SESSION);
    assert_eq!(last.enters(&for_conversation("1")), "web");
    let mut next = programs(&node, SESSION);
    assert_eq!(next.enters(&with_before("web-2")), "web-2");
    assert!(last.listed().is_empty(), "it is still there");
}

/// A server may enter only with the first call of its session, and that may come when there is a newer session already.
#[tokio::test]
async fn an_older_session_that_enters_later_does_not_take_the_mailbox() {
    let root = tempfile::tempdir().unwrap();
    let node = start(&folders(&root));
    let mut last = programs(&node, SESSION);
    // Start times are whole seconds on a Mac, and hundredths on Linux.
    let mut next = poll_for("a session that was started later", || {
        let next = programs(&node, SESSION);
        (next.session().started > last.session().started).then_some(next)
    });
    assert_eq!(next.enters(&for_conversation("1")), "web");
    assert_eq!(last.enters(&for_conversation("1")), "web-2");
    assert!(next.listed().is_empty(), "it is still there");
}

/// The mailbox had both, and the session is with the second one now.
#[tokio::test]
async fn a_session_that_went_on_with_another_conversation_keeps_its_mailbox() {
    let root = tempfile::tempdir().unwrap();
    let node = start(&folders(&root));
    let mut last = programs(&node, SESSION);
    assert_eq!(last.enters(&for_conversation("1")), "web");
    last.ask(&Request::Conversation("2".into())).unwrap();
    let mut next = programs(&node, SESSION);
    assert_eq!(next.enters(&for_conversation("1")), "web-2");
    assert!(last.listed().is_empty(), "it is still there");
}

#[tokio::test]
async fn another_folder_or_conversation_is_another_mailbox() {
    let in_api = enter_for("/src/api", None, "1", true);
    for (other, its) in [(in_api, "api"), (for_conversation("2"), "web-2")] {
        let root = tempfile::tempdir().unwrap();
        let node = start(&folders(&root));
        let mut one = programs(&node, SESSION);
        assert_eq!(one.enters(&for_conversation("1")), "web");
        let mut two = programs(&node, SESSION);
        assert_eq!(two.enters(&other), its);
        assert!(one.listed().is_empty(), "it is still there");
    }
}
