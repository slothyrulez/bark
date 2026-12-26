//! A session of Claude Code in which no hook of bark runs, such as one in a folder that Claude Code does not trust.
//! Nothing wakes it, and bark says so: to whoever writes to it, to the session, and to the user. The node runs in
//! the test, which moves its time on.

mod place;
mod server;

use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread::JoinHandle;
use std::time::Duration;

use bark_node::Node;
use bark_testkit::process;
use place::{BARK, Place, extension};
use serde_json::{Value, json};
use server::{Server, as_claude, nothing_wakes, sees};
use tokio::sync::oneshot;
use tokio::time::Instant;

/// Its time goes on by hand, besides the real one.
struct Timed {
    later: Arc<AtomicU64>,
    stop: Option<oneshot::Sender<()>>,
    thread: Option<JoinHandle<()>>,
}

impl Timed {
    /// It started before every session.
    fn start(place: &Place) -> Self {
        Self::start_as(place, |node| node.since(0))
    }

    fn start_as(place: &Place, change: fn(Node) -> Node) -> Self {
        let later = Arc::new(AtomicU64::new(0));
        let (stop, stopped) = oneshot::channel::<()>();
        let (ready, is_ready) = std::sync::mpsc::channel();
        let (folders, its) = (place.folders.clone(), Arc::clone(&later));
        let thread = std::thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            runtime.block_on(async {
                let node = Node::start(&folders, None).await.unwrap();
                let node = change(node.settled_after(Duration::ZERO, Duration::ZERO));
                let node = node.hook_clock(move || {
                    Instant::now() + Duration::from_secs(its.load(Ordering::Relaxed))
                });
                ready.send(()).unwrap();
                node.run(async { drop(stopped.await) }).await;
            });
        });
        is_ready.recv_timeout(process::LIMIT).unwrap();
        Self {
            later,
            stop: Some(stop),
            thread: Some(thread),
        }
    }

    fn goes_on(&self, seconds: u64) {
        self.later.fetch_add(seconds, Ordering::Relaxed);
    }
}

impl Drop for Timed {
    fn drop(&mut self) {
        drop(self.stop.take());
        if let Some(thread) = self.thread.take() {
            let ended = thread.join();
            assert!(ended.is_ok() || std::thread::panicking());
        }
    }
}

/// A session of an agent program of its own, which is a shell here. All others are of the process of the test, for
/// which `hook` speaks.
fn without_hooks(place: &Place, folder: &str) -> Server {
    let mut command = Command::new("sh");
    // It must not become `bark mcp` itself.
    command.args(["-c", "\"$0\" mcp; exit $?", BARK]);
    command.envs(place.environment());
    as_claude(&mut command, "cli", folder);
    Server::session(command)
}

/// Runs this hook to its end, as from the sessions that the test started itself.
fn hook(place: &Place, what: &str) {
    extension("claude");
    let mut hook = Command::new(BARK);
    hook.args(["hook", what])
        .envs(place.environment())
        .env("CLAUDE_CODE_ENTRYPOINT", "cli")
        .env("CLAUDE_PID", std::process::id().to_string())
        .env_remove("CLAUDE_CODE_SESSION_ID")
        .env_remove("CLAUDE_JOB_DIR")
        .stdin(Stdio::null());
    let ran = process::run(&mut hook);
    assert!(ran.status.success(), "{ran:?}");
}

fn bark(place: &Place, args: &[&str]) -> String {
    let ran = process::run(Command::new(BARK).args(args).envs(place.environment()));
    String::from_utf8([ran.stdout, ran.stderr].concat()).unwrap()
}

/// `other` has no hooks. When a minute is over for it, one is over for all that came before it.
fn a_minute_is_over(node: &Timed, web: &mut Server, other: &str) {
    node.goes_on(61);
    nothing_wakes(web, other);
    node.goes_on(1000);
}

/// What everybody is told of `web`, which bark is not certain about.
const RUNS: &str = "Running, sees a message later: web.";

#[test]
fn everybody_hears_that_nothing_wakes_a_session_without_hooks() {
    let place = Place::new();
    let node = Timed::start(&place);
    let mut api = without_hooks(&place, "/src/api");
    assert_eq!(api.name(), "api");
    let mut web = Server::ready(&place, "/src/web");
    hook(&place, "unread");
    let to_api = |more: Value| {
        let mut send = json!({"to": "api", "text": "hello"});
        send.as_object_mut()
            .unwrap()
            .extend(more.as_object().unwrap().clone());
        send
    };
    // Not yet: its hook may come.
    let said = web.works("send", to_api(json!({})));
    assert!(
        said.starts_with("api: delivered, maybe not seen yet, id "),
        "{said}"
    );
    assert!(sees(&mut web, "Running, sees a message later: api."));

    a_minute_is_over(&node, &mut web, "api");
    let said = web.works("send", to_api(json!({})));
    let words = "api: delivered, but nothing wakes that session. It sees the message when it calls `inbox`, for \
         example because its user asks it to, id ";
    assert!(said.starts_with(words), "{said}");
    assert_eq!(said.lines().count(), 1, "{said}");
    // One that wakes nobody has words for that.
    for quiet in [
        web.works("send", to_api(json!({"no_hurry": true}))),
        web.works("send", json!({"to": "*", "text": "hello"})),
    ] {
        assert!(
            quiet.starts_with("api: delivered, maybe not seen yet"),
            "{quiet}"
        );
    }
    assert!(!web.works("who", json!({})).contains("Nothing wakes you"));

    // Its user hears it from the session, but only once, and from bark.
    let state = "You are api.\nNothing wakes you: no hook of bark has reported in this session.";
    let who = api.works("who", json!({}));
    let ask = " Tell your user: `bark test api` says what to do.";
    assert!(who.starts_with(&format!("{state}{ask}\n")), "{who}");
    for _ in 0..2 {
        let who = api.works("who", json!({}));
        assert!(who.starts_with(&format!("{state}\n")), "{who}");
    }
    let status = bark(&place, &["status"]);
    assert!(
        status.contains("  api (Claude Code): running, nothing wakes it, 4 unread"),
        "{status}"
    );
    assert!(
        status.contains("  web (Claude Code): running\n"),
        "{status}"
    );
    let status: Value = serde_json::from_str(&bark(&place, &["status", "--json"])).unwrap();
    let of = |name: &str| {
        let all = status["mailboxes"].as_array().unwrap().iter();
        let its = all.clone().find(|it| it["name"] == name).unwrap();
        (its["state"].clone(), its["nothing_wakes"].clone())
    };
    assert_eq!(of("api"), (json!("running"), json!(true)));
    assert_eq!(of("web"), (json!("running"), Value::Null));
    let said = bark(&place, &["test", "api"]);
    assert!(
        said.contains(
            "nothing wakes api: no hook of bark has reported in that session. What to do: https://"
        ),
        "{said}"
    );
}

/// Its hook spoke to the node before, and does not speak again until the turn is over. The session itself still
/// knows.
#[test]
fn a_node_that_starts_during_a_long_turn_does_not_take_a_session_for_one_without_hooks() {
    let place = Place::new();
    let node = Timed::start(&place);
    let mut web = Server::ready(&place, "/src/web");
    assert_eq!(web.name(), "web");
    hook(&place, "unread");
    // The server hears that a moment later.
    std::thread::sleep(Duration::from_millis(500));
    drop(node);
    let node = Timed::start(&place);
    assert_eq!(web.name(), "web");
    let mut api = without_hooks(&place, "/src/api");
    assert_eq!(api.name(), "api");
    // The second connection of the server comes back only after a second.
    std::thread::sleep(Duration::from_secs(3));
    a_minute_is_over(&node, &mut web, "api");
    assert!(sees(&mut api, RUNS));
}

/// The node was started again, and then the server: neither of them knows of the hooks from before.
#[test]
fn of_a_session_from_before_the_node_it_does_not_say_that_nothing_wakes_it() {
    let place = Place::new();
    // This node says itself when it started, and `web` is of the process that it runs in.
    let node = Timed::start_as(&place, |node| node);
    let mut web = Server::ready(&place, "/src/web");
    assert_eq!(web.name(), "web");
    // On a Mac the start of a process is known to the second.
    std::thread::sleep(Duration::from_millis(1100));
    let mut api = without_hooks(&place, "/src/api");
    assert_eq!(api.name(), "api");
    a_minute_is_over(&node, &mut web, "api");
    assert!(sees(&mut api, RUNS));
    let who = web.works("who", json!({}));
    assert!(!who.contains("Nothing wakes you"), "{who}");
}

/// As after `/mcp reconnect`: the same Claude Code, whose hooks have reported.
#[test]
fn a_second_server_of_the_same_agent_program_needs_no_hook_of_its_own() {
    let place = Place::new();
    let node = Timed::start(&place);
    let first = Server::ready(&place, "/src/web");
    hook(&place, "unread");
    first.end();
    let mut web = Server::ready(&place, "/src/web");
    assert_eq!(web.name(), "web");
    let mut api = without_hooks(&place, "/src/api");
    assert_eq!(api.name(), "api");
    a_minute_is_over(&node, &mut web, "api");
    assert!(sees(&mut api, RUNS));
}

/// `claude -p` ends by itself, and no hook of it waits. Nor does bark know what wakes a program that it has no name
/// for.
#[test]
fn of_sessions_that_nobody_uses_and_of_unknown_programs_it_says_nothing() {
    let place = Place::new();
    let node = Timed::start(&place);
    let mut web = Server::start_as("sdk-cli", &place, "/src/web");
    web.initialize("2025-11-25");
    assert_eq!(web.name(), "web");
    let mut other = Server::start(&place, "/src/db");
    other.initialize_as(
        json!({"name": "zebra-client", "version": "1"}),
        "2025-11-25",
    );
    assert_eq!(other.name(), "db");
    let mut api = without_hooks(&place, "/src/api");
    assert_eq!(api.name(), "api");
    a_minute_is_over(&node, &mut web, "api");
    assert!(sees(&mut api, "Running, sees a message later: db, web."));
}
