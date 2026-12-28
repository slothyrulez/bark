//! A session of Claude Code in which no hook of bark runs, such as one with `disableAllHooks` in its settings. Nothing
//! wakes it, and bark says so: to whoever writes to it, to the session, and to the user. The node runs in the test,
//! which moves its time on.

mod place;
mod server;

use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread::JoinHandle;
use std::time::Duration;

use bark_node::Node;
use bark_testkit::process;
use bark_testkit::wait::poll_until;
use place::{BARK, Place, extension};
use serde_json::{Value, json};
use server::{Server, as_another, as_claude, listens, nothing_wakes, only_runs, sees};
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
    let never = format!("Nothing wakes these, they see a message when they call `inbox`: {other}.");
    // Its server says a little after it has entered that no hook came, and the minute counts from then.
    poll_until("a minute is over", || {
        node.goes_on(61);
        sees(web, &never)
    });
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
    let who = web.works("who", json!({}));
    assert!(!who.contains("Nothing wakes you"), "{who}");
}

/// An editor, or another program that uses Claude, goes on after the answer. The hook that would wake it ends at once there,
/// but others report, so nobody would hear of it.
#[test]
fn of_a_claude_in_an_editor_everybody_hears_at_once_that_nothing_wakes_it() {
    for entry in ["sdk-ts", "claude-vscode"] {
        let place = Place::new();
        let _node = Timed::start(&place);
        let mut api = without_hooks(&place, "/src/api");
        assert_eq!(api.name(), "api");
        let mut web = Server::start_as(entry, &place, "/src/web");
        web.initialize("2025-11-25");
        // With its first call: it may be the only one before the agent ends its turn to wait for an answer.
        let who = web.works("who", json!({}));
        assert!(
            who.starts_with(
                "You are web.\nNothing wakes you: bark wakes Claude Code only in a terminal. So do not end your turn"
            ),
            "{who}"
        );
        nothing_wakes(&mut api, "web");
        // This one says only how much is unread.
        hook(&place, "unread");
        nothing_wakes(&mut api, "web");
        let said = api.works("send", json!({"to": "web", "text": "hello"}));
        assert!(
            said.starts_with("web: delivered, but nothing wakes that session."),
            "{said}"
        );
        let status = bark(&place, &["status"]);
        assert!(
            status.contains("web (Claude Code): running, nothing wakes it"),
            "{status}"
        );
        let test = bark(&place, &["test", "web"]);
        assert!(
            test.contains("or it is Claude Code outside of a terminal"),
            "{test}"
        );
    }
}

/// It may never call `who` before it ends its turn to wait for the answer. Once is enough for each server, and `who` says it
/// each time that it is asked.
#[test]
fn a_claude_in_an_editor_that_only_sends_hears_once_that_nothing_wakes_it() {
    let hears = |said: &str| said.contains("\nNothing wakes you: bark wakes Claude Code only in");
    let to_api = || json!({"to": "api", "text": "hello"});
    let place = Place::new();
    let _node = Timed::start(&place);
    let mut api = without_hooks(&place, "/src/api");
    assert_eq!(api.name(), "api");
    let session = |folder| {
        let mut session = Server::start_as("claude-vscode", &place, folder);
        session.initialize("2025-11-25");
        session
    };

    let mut sends = session("/src/web");
    let said = sends.works("send", to_api());
    assert!(said.starts_with("api: delivered, "), "{said}");
    assert!(hears(&said), "{said}");
    let said = sends.works("send", to_api());
    assert!(!hears(&said), "{said}");
    assert!(hears(&sends.works("who", json!({}))));

    let mut asks = session("/src/db");
    assert!(hears(&asks.works("who", json!({}))));
    let said = asks.works("send", to_api());
    assert!(!hears(&said), "{said}");

    // One that has another name by then, and whose first message went to nobody.
    let mut renamed = session("/src/docs");
    renamed.works("rename", json!({"name": "pages"}));
    let said = renamed.fails("send", json!({"to": "nobody", "text": "hello"}));
    assert!(!hears(&said), "{said}");
    let said = renamed.works("send", to_api());
    assert!(hears(&said), "{said}");
}

/// Should its hook wait there after all, then that counts.
#[test]
fn a_claude_in_an_editor_that_is_woken_hears_nothing_else() {
    let place = Place::new();
    let _node = Timed::start(&place);
    let mut api = without_hooks(&place, "/src/api");
    assert_eq!(api.name(), "api");
    let mut web = Server::start_as("sdk-ts", &place, "/src/web");
    web.initialize("2025-11-25");
    assert_eq!(web.name(), "web");
    extension("claude");
    let mut waits = Command::new(BARK)
        .args(["hook", "wait"])
        .envs(place.environment())
        .env("CLAUDE_CODE_ENTRYPOINT", "cli")
        .env("CLAUDE_PID", std::process::id().to_string())
        .env_remove("CLAUDE_CODE_SESSION_ID")
        .env_remove("CLAUDE_JOB_DIR")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    poll_until("web is woken", || {
        sees(&mut api, "Your message wakes: web.")
    });
    let who = web.works("who", json!({}));
    assert!(!who.contains("Nothing wakes you"), "{who}");
    let said = web.works("send", json!({"to": "api", "text": "hello"}));
    assert!(!said.contains("Nothing wakes you"), "{said}");
    api.works("send", json!({"to": "web", "text": "hello"}));
    assert_eq!(process::ended(&mut waits).code(), Some(2));
}

/// A window of pi: this test is pi, and starts bark's server and the one that waits.
struct Window {
    web: Server,
    /// Where pi keeps its settings.
    agent: tempfile::TempDir,
    environment: Vec<(&'static str, std::path::PathBuf)>,
}

impl Window {
    fn new(place: &Place, wakes: bool) -> Self {
        extension("pi");
        let agent = tempfile::tempdir().unwrap();
        let folder = place.folders.data.with_file_name("web");
        std::fs::create_dir_all(&folder).unwrap();
        let mut environment = place.environment().to_vec();
        environment.push(("PI_CODING_AGENT_DIR", agent.path().into()));
        let mut command = Command::new(BARK);
        command.arg("mcp").envs(environment.clone());
        as_another(&mut command, &folder)
            .env("BARK_CONVERSATION", "019b5a3c-7d1e-7c42-9f0a-3b6d5e8f1a27")
            .env("BARK_WINDOW", "true");
        let mut web = Server::run(command);
        web.initialize_as(json!({"name": "pi", "version": "1.11.0"}), "2025-11-25");
        let window = Self {
            web,
            agent,
            environment,
        };
        window.wakes(wakes);
        window
    }

    fn wakes(&self, wakes: bool) {
        let file = self.agent.path().join("bark.toml");
        std::fs::write(file, format!("wake = {wakes}\n")).unwrap();
    }

    /// `bark-pi wait`, as pi's file starts it.
    fn waits(&self) -> Command {
        let mut waits = Command::new(extension("pi"));
        waits
            .args(["--bark", BARK, "wait", "--session"])
            .arg(std::process::id().to_string())
            .envs(self.environment.clone())
            .env_remove("CLAUDE_PID")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped());
        waits
    }
}

/// The user chose that, so it is said at once, and stays so: bark's server has two reasons to give then. The first one
/// that waits ends it for good, also for a node that comes later.
#[test]
fn in_pi_it_is_so_as_long_as_its_user_has_turned_waking_off() {
    let place = Place::new();
    let node = Timed::start(&place);
    let mut window = Window::new(&place, false);
    let mut api = without_hooks(&place, "/src/api");
    assert_eq!(window.web.name(), "web");
    nothing_wakes(&mut api, "web");
    node.goes_on(61);
    // One whose word was replaced would give it again after half a minute.
    let until = std::time::Instant::now() + Duration::from_secs(40);
    while std::time::Instant::now() < until {
        let who = api.works("who", json!({}));
        assert!(
            who.contains("Nothing wakes these, they see a message when they call `inbox`: web."),
            "{who}"
        );
        std::thread::sleep(Duration::from_millis(200));
    }
    // To the session it is no fault to tell its user of.
    let who = window.web.works("who", json!({}));
    assert!(!who.contains("Nothing wakes you"), "{who}");

    window.wakes(true);
    let mut waiter = window.waits().spawn().unwrap();
    listens(&mut api, "web");
    drop(waiter.stdin.take());
    // It had no word that pi has a line.
    assert_eq!(process::ended(&mut waiter).code(), Some(1));
    only_runs(&mut api, "web");
    // Everybody else knows it before the server of the session, and nothing shows when that has heard it.
    std::thread::sleep(Duration::from_secs(1));
    drop(node);
    let node = Timed::start(&place);
    assert_eq!(window.web.name(), "web");
    assert_eq!(api.name(), "api");
    std::thread::sleep(Duration::from_secs(3));
    a_minute_is_over(&node, &mut window.web, "api");
    assert!(sees(&mut api, RUNS));
}

/// When each word that pi has the line was lost, `bark-pi` wakes the window no more, and says so for as long as it is idle.
#[test]
fn in_pi_it_is_so_when_waking_was_given_up() {
    let place = Place::new();
    let node = Timed::start(&place);
    let mut window = Window::new(&place, true);
    let mut api = without_hooks(&place, "/src/api");
    assert_eq!(window.web.name(), "web");
    api.works("send", json!({"to": "web", "text": "hello"}));
    let gives_up = |window: &Window| window.waits().arg("--gave-up").spawn().unwrap();
    let mut gave_up = gives_up(&window);
    nothing_wakes(&mut api, "web");
    // As where its user turned that off, the session itself is not told: it reads this in a turn, and then it is not so.
    let who = window.web.works("who", json!({}));
    assert!(!who.contains("Nothing wakes you"), "{who}");
    let test = bark(&place, &["test", "web"]);
    assert!(test.contains("or gave up after three tries"), "{test}");
    // The next node hears it too.
    drop(node);
    let _node = Timed::start(&place);
    assert_eq!(api.name(), "api");
    nothing_wakes(&mut api, "web");
    // In a turn nobody says so.
    drop(gave_up.stdin.take());
    let ended = gave_up.wait_with_output().unwrap();
    assert_eq!(ended.status.code(), Some(1));
    assert_eq!(
        String::from_utf8(ended.stdout).unwrap(),
        "",
        "it told of mail"
    );
    only_runs(&mut api, "web");

    // Until something waits for the mail again, or waking is turned off. What the session has read wakes nobody.
    window.web.works("inbox", json!({}));
    let mut gave_up = gives_up(&window);
    nothing_wakes(&mut api, "web");
    let mut waiter = window.waits().spawn().unwrap();
    listens(&mut api, "web");
    // `ended` closes the input, which would end it too.
    let input = gave_up.stdin.take();
    assert_eq!(process::ended(&mut gave_up).code(), Some(1));
    drop(input);
    drop(waiter.stdin.take());
    process::ended(&mut waiter);
    let mut gave_up = gives_up(&window);
    nothing_wakes(&mut api, "web");
    window.wakes(false);
    let _input = gave_up.stdin.take();
    assert_eq!(process::ended(&mut gave_up).code(), Some(3));
}

/// Then none waits before the first turn has ended. The one that pi's file starts and ends at once is enough, whether
/// waking is on or not, and it is told of no mail.
#[test]
fn a_pi_that_was_started_with_a_prompt_is_not_said_to_wake_for_nothing() {
    for wakes in [true, false] {
        let place = Place::new();
        let node = Timed::start(&place);
        let mut api = without_hooks(&place, "/src/api");
        assert_eq!(api.name(), "api");
        let mut window = Window::new(&place, wakes);
        poll_until("web", || sees(&mut api, RUNS));
        api.works("send", json!({"to": "web", "text": "hello"}));
        let ran = process::run(&mut window.waits());
        assert_eq!(ran.status.code(), Some(if wakes { 1 } else { 3 }));
        assert_eq!(String::from_utf8(ran.stdout).unwrap(), "");
        node.goes_on(1000);
        std::thread::sleep(Duration::from_secs(1));
        assert!(sees(&mut api, RUNS));
        let who = window.web.works("who", json!({}));
        assert!(!who.contains("Nothing wakes you"), "{who}");
        if wakes {
            let mut waiter = window.waits().spawn().unwrap();
            let mut line = String::new();
            let mut out = std::io::BufReader::new(waiter.stdout.take().unwrap());
            std::io::BufRead::read_line(&mut out, &mut line).unwrap();
            assert!(line.starts_with("bark: 1 new from session api."), "{line}");
            drop(waiter.stdin.take());
            process::ended(&mut waiter);
        }
    }
}

/// A session of OpenCode that begins with a long turn: nothing waits for its mail then, and nobody shall hear that nothing
/// wakes it. This test is bark's plugin in there.
#[test]
fn an_opencode_that_begins_with_a_turn_is_not_said_to_wake_for_nothing() {
    let place = Place::new();
    let node = Timed::start(&place);
    let mut api = without_hooks(&place, "/src/api");
    assert_eq!(api.name(), "api");
    let settings = tempfile::tempdir().unwrap();
    std::fs::write(settings.path().join("bark.toml"), "wake = true\n").unwrap();
    let folder = place.folders.data.with_file_name("web");
    std::fs::create_dir_all(&folder).unwrap();
    let mut command = Command::new(extension("opencode"));
    command.args(["--bark", BARK, "session"]);
    command.envs(place.environment());
    as_another(&mut command, &folder)
        .env("OPENCODE_CONFIG_DIR", settings.path())
        .env("BARK_CONVERSATION", "ses_d485d6fe4ffey7pO9Dp5qkCtcq")
        .env("BARK_WINDOW", "true")
        .stdin(Stdio::piped())
        .stdout(Stdio::null());
    let mut session = command.spawn().unwrap();
    let mut plugin = session.stdin.take().unwrap();
    std::io::Write::write_all(&mut plugin, b"{\"version\":1}\n").unwrap();
    poll_until("web", || sees(&mut api, RUNS));
    // It says that by a program of its own, which takes a moment.
    std::thread::sleep(Duration::from_secs(2));
    node.goes_on(1000);
    std::thread::sleep(Duration::from_secs(1));
    assert!(sees(&mut api, RUNS));
    drop(plugin);
    assert!(process::ended(&mut session).success());
}
