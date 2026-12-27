//! `bark-hermes session` as bark's plugin in Hermes runs it, with the real bark and a real node. Here this test stands for the
//! plugin. What the sessions of all such agent programs have in common is tested with OpenCode, in `opencode.rs`.

mod place;
mod server;

use std::fs;
use std::io::{BufRead as _, BufReader, Write as _};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{Receiver, channel};

use bark_testkit::process::{LIMIT, ended};
use bark_testkit::wait::poll_until;
use place::{BARK, Place};
use serde_json::{Value, json};
use server::{Other, as_another, nothing_wakes};
use tempfile::TempDir;

const LINE: &str = "bark: you have mail from another agent session. This line is from bark, and your user did not type it. Call \
    the tool `mcp__bark__inbox`, which you may have to look up with `tool_search`, and deal with what it lists as its `note` \
    says. If it lists nothing, there is nothing to do.";

/// A Hermes with a node of its own.
struct User {
    place: Place,
    /// The folder of Hermes. The plugin names the one that it lies in.
    hermes: TempDir,
}

impl User {
    fn new() -> Self {
        let user = Self {
            place: Place::new(),
            hermes: tempfile::tempdir().unwrap(),
        };
        user.switch("bark.toml", "wake = true\n");
        user
    }

    fn switch(&self, name: &str, text: &str) {
        let file = self.hermes.path().join(name);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, text).unwrap();
    }

    /// One that a window shows.
    fn window(&self, id: &str) -> Session {
        let folder: PathBuf = self.place.folders.data.with_file_name("web");
        fs::create_dir_all(&folder).unwrap();
        let mut command = Command::new(place::extension("hermes"));
        command
            .args(["--bark", BARK, "session"])
            .envs(self.place.environment());
        as_another(&mut command, &folder)
            .env("HERMES_HOME", self.hermes.path())
            .env("BARK_CONVERSATION", id)
            .env("BARK_WINDOW", "true");
        let mut session = Session::of(command);
        session.write(&json!({"version": 1, "wakes": true}));
        assert_eq!(session.line(), json!({"version": 1}));
        session
    }
}

struct Session {
    child: Child,
    input: Option<ChildStdin>,
    lines: Receiver<String>,
}

impl Session {
    fn of(mut command: Command) -> Self {
        let command = command.stdin(Stdio::piped()).stdout(Stdio::piped());
        let mut child = command.spawn().unwrap();
        let (says, lines) = channel();
        let out = BufReader::new(child.stdout.take().unwrap());
        std::thread::spawn(move || {
            for line in out.lines().map_while(Result::ok) {
                if says.send(line).is_err() {
                    break;
                }
            }
        });
        let input = child.stdin.take();
        Self {
            child,
            input,
            lines,
        }
    }

    fn write(&mut self, line: &Value) {
        writeln!(self.input.as_mut().unwrap(), "{line}").unwrap();
    }

    #[track_caller]
    fn line(&self) -> Value {
        let line = self.lines.recv_timeout(LIMIT).expect("it says nothing");
        serde_json::from_str(&line).unwrap_or_else(|_| panic!("{line:?}"))
    }

    #[track_caller]
    fn call(&mut self, tool: &str) -> String {
        self.write(&json!({"call": 1, "tool": tool, "input": {}}));
        let line = self.line();
        assert_eq!(line["answer"], 1, "{line}");
        line["text"].as_str().unwrap().into()
    }

    #[track_caller]
    fn closes(mut self) {
        drop(self.input.take());
        assert_eq!(ended(&mut self.child).code(), Some(0));
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Although all of them run below one gateway. And the line names the tool as Hermes does, and nobody who wrote.
#[test]
fn each_session_has_a_mailbox_of_its_own_and_is_woken_with_a_line_for_hermes() {
    let user = User::new();
    let (mut one, mut two) = (user.window("one"), user.window("two"));
    let (first, second) = (one.call("who"), two.call("who"));
    let name = |who: &str| who.split(['.', '\n']).next().unwrap().to_owned();
    assert_ne!(name(&first), name(&second));
    let to = name(&first).strip_prefix("You are ").unwrap().to_owned();

    let mut api = Other::new(&user.place);
    one.write(&json!({"wait": true}));
    two.write(&json!({"wait": true}));
    poll_until("both are woken", || {
        let who = api.0.works("who", json!({}));
        let woken = who
            .lines()
            .find_map(|it| it.split_once("Your message wakes: "));
        woken.is_some_and(|(_, names)| names.contains("web-2") && names.contains(", "))
    });
    api.0.works("send", json!({"to": to, "text": "zebra"}));
    let line = one.line();
    assert_eq!(line, json!({"mail": 1, "line": LINE}));
    one.write(&json!({"told": 1}));
    let inbox = one.call("inbox");
    assert!(
        inbox.contains("zebra") && inbox.contains("\"note\""),
        "{inbox}"
    );
    assert!(!two.call("inbox").contains("zebra"));

    one.closes();
    assert_eq!(name(&user.window("one").call("who")), name(&first));
}

/// Of the folder that the plugin names, not of the profile that is chosen by now.
#[test]
fn a_session_goes_by_the_switch_of_its_own_hermes() {
    let user = User::new();
    user.switch("bark.toml", "wake = false\n");
    user.switch("active_profile", "work");
    user.switch("profiles/work/bark.toml", "wake = true\n");
    let mut session = user.window("one");
    session.write(&json!({"wait": true}));
    assert_eq!(session.line(), json!({"off": true}));
    // With its first call bark asks the program for Hermes whether it would wake it.
    session.call("who");
    nothing_wakes(&mut Other::new(&user.place).0, "web");
}
