//! Claude Code can move a session to the background. It goes on in another process, and the one in the
//! terminal stays as its window. Here this test stands for the process in the background.

mod place;
mod server;

use std::fs;
use std::io::Write as _;
use std::path::PathBuf;
use std::process::{Command, Stdio};

use bark_node::{Process, Reply, Request};
use bark_testkit::process;
use place::{BARK, Place, ask};
use serde_json::{Value, json};
use server::{Server, as_claude};
use tempfile::TempDir;

const JOB: &str = "4f6147ba";

const MOVED: &str = "bark: your session moved to the background, and you are front there too, with the mail of \
    that name.";

/// What Claude Code writes about its sessions.
struct Claude(TempDir);

impl Claude {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        fs::create_dir_all(root.path().join("sessions")).unwrap();
        Self(root)
    }

    fn job(&self) -> PathBuf {
        self.0.path().join("jobs").join(JOB)
    }

    /// As 2.1.357 does it, with less.
    fn write(&self, process: Process, changes: Value) {
        let mut session = json!({"pid": process.pid, "procStart": process.started.to_string(),
            "sessionId": "5c85a11a-ac95-4ce2-adb0-b264b7157c48", "kind": "interactive",
            "parkedJobId": JOB, "name": "long ".repeat(1000)});
        let changes = changes.as_object().unwrap().clone();
        session.as_object_mut().unwrap().extend(changes);
        self.put(process.pid, &session.to_string());
    }

    fn put(&self, pid: i32, text: &str) {
        let file = self.0.path().join("sessions").join(format!("{pid}.json"));
        fs::write(file, text).unwrap();
    }
}

/// A session in a process of its own.
fn terminal(place: &Place, claude: &Claude, folder: &str) -> Server {
    let mut command = Command::new("sh");
    command.args(["-c", "\"$0\" mcp; exit", BARK]);
    session(command, place, claude, folder, |command| command)
}

fn background(place: &Place, claude: &Claude, folder: &str) -> Server {
    background_as(
        place,
        claude,
        folder,
        "4f6147ba-6f13-414e-a419-1c06737b3e29",
    )
}

fn background_as(place: &Place, claude: &Claude, folder: &str, conversation: &str) -> Server {
    let mut command = Command::new(BARK);
    command.arg("mcp");
    session(command, place, claude, folder, |command| {
        command
            .env("CLAUDE_CODE_SESSION_ID", conversation)
            .env("CLAUDE_JOB_DIR", claude.job())
    })
}

fn session(
    mut command: Command,
    place: &Place,
    claude: &Claude,
    folder: &str,
    more: impl FnOnce(&mut Command) -> &mut Command,
) -> Server {
    command.envs(place.environment());
    as_claude(&mut command, "cli", folder).env("CLAUDE_CONFIG_DIR", claude.0.path());
    more(&mut command);
    Server::session(command)
}

/// The process of the session with this name.
async fn process_of(place: &Place, name: &str) -> Process {
    let mut client = bark_node::Client::connect(&place.folders).await.unwrap();
    let Reply::Processes(all) = ask(&mut client, &Request::Processes).await else {
        panic!("no processes")
    };
    let its = all.into_iter().find(|(its, _)| its.to_string() == name);
    its.unwrap().1
}

/// What the agent in the background hears before a prompt.
fn prompt(place: &Place) -> String {
    let mut child = Command::new(BARK)
        .args(["hook", "unread"])
        .envs(place.environment())
        .env("CLAUDE_CODE_ENTRYPOINT", "cli")
        .env_remove("CLAUDE_CODE_SESSION_ID")
        .env_remove("CLAUDE_JOB_DIR")
        .env("CLAUDE_PID", std::process::id().to_string())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(b"{}").unwrap();
    let output = process::output(child);
    assert_eq!(output.status.code(), Some(0));
    String::from_utf8(output.stdout).unwrap()
}

#[tokio::test]
async fn a_session_that_moves_to_the_background_keeps_its_name_and_its_mail() {
    let (place, claude) = (Place::new(), Claude::new());
    let mut api = terminal(&place, &claude, "/src/api");
    assert_eq!(api.name(), "api");
    let mut old = terminal(&place, &claude, "/src/web");
    old.works("rename", json!({"name": "front"}));
    let window = process_of(&place, "front").await;
    api.works("send", json!({"to": "front", "text": "before"}));

    claude.write(window, json!({}));
    let mut new = background(&place, &claude, "/src/web");
    assert_eq!(new.name(), "front");
    api.works("send", json!({"to": "front", "text": "after"}));
    let messages = new.inbox()["messages"].clone();
    assert_eq!(messages[0]["text"], "before");
    assert_eq!(messages[1]["text"], "after");
    let heard = prompt(&place);
    assert!(heard.starts_with(&format!("{MOVED}\n")), "{heard}");
    assert!(!prompt(&place).contains("moved"), "only once");

    // Nobody works in the old one any more. Should somebody do, it is another session.
    let said = old.fails("who", json!({}));
    assert!(
        said.starts_with("Another session has your mailbox now, and you are web"),
        "{said}"
    );
    assert_eq!(new.name(), "front");
    // That one has a mailbox of its own now, and its file still says the same.
    new.end();
    let mut new = background(&place, &claude, "/src/web");
    assert_eq!(new.name(), "front");
    assert!(!prompt(&place).contains("moved"), "nothing has moved now");
}

/// What the window gets then may be older than the mailbox that went along.
#[tokio::test]
async fn a_window_that_is_used_again_takes_nothing_back() {
    let (place, claude) = (Place::new(), Claude::new());
    let mut other = terminal(&place, &claude, "/src/web");
    assert_eq!(other.name(), "web");
    let mut old = terminal(&place, &claude, "/src/web");
    old.works("rename", json!({"name": "front"}));
    claude.write(process_of(&place, "front").await, json!({}));
    let mut new = background(&place, &claude, "/src/web");
    assert_eq!(new.name(), "front");
    other.end();
    old.fails("who", json!({}));
    assert_eq!(old.name(), "web");
    new.end();
    let mut new = background(&place, &claude, "/src/web");
    assert_eq!(new.name(), "front");
    assert_eq!(old.name(), "web");
}

/// A message may wake it before its user writes anything.
#[tokio::test]
async fn it_also_hears_that_it_moved_when_it_calls_a_tool() {
    let (place, claude) = (Place::new(), Claude::new());
    let mut old = terminal(&place, &claude, "/src/web");
    old.works("rename", json!({"name": "front"}));
    claude.write(process_of(&place, "front").await, json!({}));
    let mut new = background(&place, &claude, "/src/web");
    let mut inbox = || new.ask("tools/call", json!({"name": "inbox", "arguments": {}}));
    let first = inbox()["result"]["content"].clone();
    assert_eq!(first[1]["text"], format!("\n{MOVED}"), "{first}");
    assert_eq!(inbox()["result"]["content"].as_array().unwrap().len(), 1);
}

/// The one in the terminal would only be a name behind which nobody is.
#[tokio::test]
async fn after_a_start_of_the_node_only_the_one_in_the_background_comes_back() {
    let (place, claude) = (Place::new(), Claude::new());
    let mut old = terminal(&place, &claude, "/src/web");
    old.works("rename", json!({"name": "front"}));
    claude.write(process_of(&place, "front").await, json!({}));
    let mut new = background(&place, &claude, "/src/web");
    assert_eq!(new.name(), "front");
    place.kill();
    assert_eq!(new.name(), "front");
    // Those that come back by themselves do so after a second.
    std::thread::sleep(std::time::Duration::from_millis(2500));
    let who = new.works("who", json!({}));
    assert!(
        who.contains("There is no other session on this machine."),
        "{who}"
    );
}

/// An older bark gave it one when it moved, and that may have mail and be known to others by now.
#[tokio::test]
async fn a_session_with_a_mailbox_of_its_own_keeps_that() {
    let (place, claude) = (Place::new(), Claude::new());
    let mut old = terminal(&place, &claude, "/src/web");
    old.works("rename", json!({"name": "front"}));
    let mut new = background(&place, &claude, "/src/web");
    let own = new.name();
    claude.write(process_of(&place, "front").await, json!({}));
    new.end();
    let mut new = background(&place, &claude, "/src/web");
    assert_eq!(new.name(), own);
    // It was not even disturbed: it would come back at its next call.
    process_of(&place, "front").await;
    assert_eq!(old.name(), "front");
}

/// Mail in the wrong mailbox is worse than mail that waits.
#[tokio::test]
async fn whatever_does_not_fit_moves_nothing() {
    let (place, claude) = (Place::new(), Claude::new());
    let mut old = terminal(&place, &claude, "/src/web");
    old.works("rename", json!({"name": "front"}));
    let mut elsewhere = terminal(&place, &claude, "/src/db");
    assert_eq!(elsewhere.name(), "db");
    let window = process_of(&place, "front").await;
    let other = process_of(&place, "db").await;
    // Each one is another session, which has no mailbox yet.
    let mut number = 0;
    let mut next = || {
        number += 1;
        background_as(&place, &claude, "/src/web", &format!("{JOB}-{number}"))
    };
    let mut stays = |what: &str| {
        let mut new = next();
        assert_ne!(new.name(), "front", "{what}");
        assert_ne!(new.name(), "db", "{what}");
        new.end();
    };
    stays("no file");
    for (what, change) in [
        ("a fork", json!({"parkedJobId": null})),
        ("another job", json!({"parkedJobId": "4f6147bb"})),
        ("a longer id", json!({"parkedJobId": "4f6147ba1"})),
        ("in the background too", json!({"kind": "bg"})),
        (
            "an earlier process",
            json!({"procStart": (window.started - 1).to_string()}),
        ),
        ("no start", json!({"procStart": null})),
        ("a start that is no number", json!({"procStart": "monday"})),
    ] {
        claude.write(window, change);
        stays(what);
    }
    for text in ["", "{", "[]", "7"] {
        claude.put(window.pid, text);
        stays(text);
    }
    claude.put(window.pid, "{}");
    claude.write(other, json!({}));
    stays("in another folder");
    process_of(&place, "db").await;
    claude.write(window, json!({}));
    stays("two of them");
    assert_eq!(old.name(), "front");
    assert_eq!(elsewhere.name(), "db");
    claude.put(other.pid, "{}");
    // It inherits the variable of the job that started it.
    let another = "5f6147ba-6f13-414e-a419-1c06737b3e29";
    let mut child = background_as(&place, &claude, "/src/web", another);
    assert_ne!(child.name(), "front");
    assert_eq!(next().name(), "front", "and this fits");
}
