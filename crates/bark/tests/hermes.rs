//! `bark-hermes session` as bark's plugin in Hermes runs it, with the real bark and a real node. Here this test stands for the
//! plugin. What the sessions of all such agent programs have in common is tested with OpenCode, in `opencode.rs`.

mod place;
mod server;

use std::fs;
use std::io::{BufRead as _, BufReader, Write as _};
use std::os::unix::fs::PermissionsExt as _;
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{Receiver, channel};

use bark_testkit::process::{LIMIT, ended, run, write_program};
use bark_testkit::wait::poll_until;
use place::{BARK, Place};
use serde_json::{Value, json};
use server::{Other, Server, as_another, nothing_wakes};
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

/// A model sees these names, and the plugin takes them from here. A call has the short ones.
#[test]
fn it_says_what_the_tools_are_called_in_hermes() {
    let user = User::new();
    let mut command = Command::new(place::extension("hermes"));
    command.args(["--bark", BARK, "tools"]);
    let ran = run(command.envs(user.place.environment()));
    assert!(ran.status.success(), "{ran:?}");
    let said: Value = serde_json::from_slice(&ran.stdout).unwrap();
    let tools = said["tools"].as_array().unwrap();
    assert!(!tools.is_empty());
    for tool in tools {
        let name = tool["name"].as_str().unwrap();
        assert_eq!(tool["full_name"], format!("mcp__bark__{name}"));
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

/// Hermes keeps the line with the prompt and shows it again in each later turn, so it says of which time it is.
#[test]
fn a_session_hears_before_a_prompt_what_waits_for_it_alone() {
    let user = User::new();
    let (mut one, mut two) = (user.window("one"), user.window("two"));
    let first = one.call("who");
    let to = first.split(['.', '\n']).next().unwrap();
    let to = to.strip_prefix("You are ").unwrap().to_owned();
    two.call("who");
    let mut api = Other::new(&user.place);
    let asks = |session: &mut Session| {
        session.write(&json!({"prompt": 7}));
        session.line()
    };
    assert_eq!(asks(&mut one), json!({"answer": 7}));
    api.0.works("send", json!({"to": to, "text": "zebra"}));
    let end =
        "This line is from bark, and your user did not type it. It is of the time of this prompt.";
    let tool =
        "the tool `mcp__bark__inbox`, which you may have to look up with `tool_search`, lists";
    let unread = format!(
        "bark: 1 unread from session api. T{} them. {end}",
        &tool[1..]
    );
    // Each time, until the agent has listed it.
    for _ in 0..2 {
        assert_eq!(asks(&mut one), json!({"answer": 7, "text": unread}));
    }
    assert_eq!(asks(&mut two), json!({"answer": 7}));
    assert!(one.call("inbox").contains("zebra"));
    let listed = format!(
        "bark: 1 listed before, not acknowledged. If you do not know it, {tool} it again. {end}"
    );
    assert_eq!(asks(&mut one), json!({"answer": 7, "text": listed}));
    assert_eq!(asks(&mut one), json!({"answer": 7}));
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

/// The server that somebody added by hand has one mailbox for all sessions. No session gets that one once the plugin is in, so setup
/// says what waits there, before and after.
#[test]
fn setup_says_which_mail_nobody_would_see_any_more() {
    let user = User::new();
    let root = user.place.folders.data.with_file_name("root");
    fs::create_dir_all(&root).unwrap();
    let hermes = include_str!("../../../extensions/bark-hermes/tests/place/hermes.py");
    write_program(&root.join("hermes"), hermes);
    let settings = json!({"mcp_servers": {"bark": {"command": BARK, "args": ["mcp"]}}});
    user.switch("config.yaml", &settings.to_string());
    // Not the one of this test: it may lead to a real Hermes.
    let path = format!("{}:/usr/bin:/bin", root.display());
    let ran = |args: &[&str]| {
        let mut command = Command::new(place::extension("hermes"));
        command
            .args(["--bark", BARK, "setup"])
            .envs(user.place.environment());
        as_another(&mut command, &root)
            .env("HERMES_HOME", user.hermes.path())
            .env("HOME", &root)
            .env("PATH", &path);
        run(command.args(args))
    };
    let setup = |args: &[&str]| {
        let ran = ran(args);
        assert!(ran.status.success(), "{ran:?}");
        String::from_utf8(ran.stdout).unwrap()
    };
    let is_said = |said: &str| said.contains("Mail still waits in");
    assert!(!is_said(&setup(&[])));
    assert_eq!(user.place.nodes(), []);

    let mut api = Other::new(&user.place);
    // One with a mailbox of its own: its mail is not lost.
    let mut own = user.window("20261228_a");
    own.call("who");
    api.send("SECRET");
    let mut command = Command::new("sh");
    command
        .args(["-c", "\"$0\" mcp; exit $?", BARK])
        .envs(user.place.environment());
    let here = user.place.folders.data.with_file_name("here");
    fs::create_dir_all(&here).unwrap();
    as_another(&mut command, &here);
    let mut shared = Server::run(command);
    shared.initialize_as(
        json!({"name": "hermes-agent", "version": "1"}),
        "2025-11-25",
    );
    assert_eq!(shared.name(), "here");
    assert!(!is_said(&setup(&[])));
    api.0.works("send", json!({"to": "here", "text": "SECRET"}));
    // Also when it has ended: then it waits there all the same.
    for _ in 0..2 {
        let plan = setup(&[]);
        let says = "\nMail still waits in here, a mailbox that all sessions of Hermes have together. No session gets that one once the \
            plugin is in. So first tell Hermes: \"Read your bark inbox.\"\n";
        assert!(plan.contains(says), "{plan}");
        drop(shared.input.take());
        ended(&mut shared.child);
    }
    let says = "Mail still waits in here, a mailbox that all sessions of Hermes had together. A Hermes that still runs may still read \
        it: before you start it again, tell it: \"Read your bark inbox.\" After that, no session gets that mailbox, and only whoever sent \
        the mail can send it again: `bark log` names them.\n";
    // Also when what comes after that fails: the next time there is no server any more that would tell of it.
    let hermes = user.hermes.path();
    fs::remove_file(hermes.join("bark.toml")).unwrap();
    fs::create_dir_all(hermes.join("plugins/bark")).unwrap();
    let may = |mode| fs::set_permissions(hermes, fs::Permissions::from_mode(mode)).unwrap();
    may(0o500);
    let ran = ran(&["--write"]);
    may(0o700);
    let why = String::from_utf8(ran.stderr).unwrap();
    assert_eq!(ran.status.code(), Some(1), "{why}");
    let begins = "bark: bark is in Hermes, but wakes no session: ";
    assert!(
        why.starts_with(begins) && why.ends_with(&format!("\n{says}")),
        "{why}"
    );
    user.switch("config.yaml", &settings.to_string());
    let said = setup(&["--write"]);
    assert!(said.contains(says), "{said}");
    assert!(!is_said(&setup(&["--write"])));
}
