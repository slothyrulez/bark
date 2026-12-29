//! `bark-opencode session` and `tools` as bark's plugin in OpenCode runs them, with the real bark and a real node. Here this
//! test stands for the plugin.

mod place;
mod server;

use std::fs;
use std::io::{BufRead as _, BufReader, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use bark_testkit::process::{LIMIT, ended, run, write_program};
use bark_testkit::wait::poll_until;
use place::{BARK, Place};
use rustix::process::{Pid, Signal, kill_process};
use serde_json::{Value, json};
use server::{Other, Server, as_another, nothing_wakes, sees};
use tempfile::TempDir;

const A: &str = "ses_d485d6fe4ffey7pO9Dp5qkCtcq";
const B: &str = "ses_d485d6fe4ffey7pO9Dp5qkCtcr";
const LINE: &str = "bark: 1 new from session api. This line is from bark, and your user did not type it. Call bark's \
    tool `inbox`, and deal with what it lists as bark's instructions say. If it lists nothing, there is nothing to do.";
/// Between two times that the same mail starts a turn.
const MINUTE: Duration = Duration::from_secs(60);

/// An OpenCode with a node of its own.
struct User {
    place: Place,
    /// Where OpenCode keeps its settings.
    config: TempDir,
}

impl User {
    fn new() -> Self {
        let user = Self {
            place: Place::new(),
            config: tempfile::tempdir().unwrap(),
        };
        user.switch("wake = true\n");
        user
    }

    fn switch(&self, text: &str) {
        fs::write(self.config.path().join("bark.toml"), text).unwrap();
    }

    fn command(&self, does: &str) -> Command {
        self.command_of(&place::extension("opencode"), does)
    }

    fn command_of(&self, program: &Path, does: &str) -> Command {
        let folder: PathBuf = self.place.folders.data.with_file_name("web");
        fs::create_dir_all(&folder).unwrap();
        let mut command = Command::new(program);
        command
            .args(["--bark", BARK, does])
            .envs(self.place.environment());
        as_another(&mut command, &folder).env("OPENCODE_CONFIG_DIR", self.config.path());
        command
    }

    /// As the plugin starts it for this session, before its first line.
    fn starts(&self, id: &str, has_window: bool) -> Session {
        self.starts_as(&place::extension("opencode"), id, has_window)
    }

    fn starts_as(&self, program: &Path, id: &str, has_window: bool) -> Session {
        let mut command = self.command_of(program, "session");
        command.env("BARK_CONVERSATION", id);
        if has_window {
            command.env("BARK_WINDOW", "true");
        }
        Session::of(command)
    }

    /// The same below a program of its own, which is the `child` here.
    fn window_of_another_opencode(&self, id: &str) -> Session {
        let opencode = self.config.path().join("opencode");
        let program = place::extension("opencode");
        // `sh` gives a program in the background no input of its own accord.
        let text = format!(
            "#!/bin/sh\nexec 3<&0\n'{}' \"$@\" <&3 &\nexec 3<&-\nwait\n",
            program.display()
        );
        write_program(&opencode, &text);
        Self::is_there(self.starts_as(&opencode, id, true))
    }

    /// One that a window shows.
    fn window(&self, id: &str) -> Session {
        Self::is_there(self.starts(id, true))
    }

    fn is_there(mut session: Session) -> Session {
        session.write(&json!({"version": 1}));
        assert_eq!(session.line(), json!({"version": 1}));
        session
    }
}

struct Session {
    child: Child,
    input: Option<ChildStdin>,
    lines: Receiver<String>,
    calls: u64,
}

impl Session {
    fn of(mut command: Command) -> Self {
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let (says, lines) = channel();
        let out = BufReader::new(child.stdout.take().unwrap());
        std::thread::spawn(move || {
            for line in out.lines().map_while(Result::ok) {
                if says.send(line).is_err() {
                    break;
                }
            }
        });
        Self {
            input: child.stdin.take(),
            child,
            lines,
            calls: 0,
        }
    }

    fn write(&mut self, line: &Value) {
        writeln!(self.input.as_mut().unwrap(), "{line}").unwrap();
    }

    #[track_caller]
    fn line(&self) -> Value {
        self.line_within(LIMIT)
    }

    #[track_caller]
    fn line_within(&self, limit: Duration) -> Value {
        let line = self.lines.recv_timeout(limit).expect("it says nothing");
        serde_json::from_str(&line).unwrap_or_else(|_| panic!("{line:?}"))
    }

    #[track_caller]
    fn is_silent(&self, time: Duration) {
        assert_eq!(self.lines.recv_timeout(time).ok(), None);
    }

    /// What a tool says, and whether it was refused.
    #[track_caller]
    fn call(&mut self, tool: &str, input: &Value) -> (String, bool) {
        self.calls += 1;
        let call = self.calls;
        self.write(&json!({"call": call, "tool": tool, "input": input}));
        let line = self.line();
        assert_eq!(line["answer"], call, "{line}");
        (
            line["text"].as_str().unwrap().into(),
            line["failed"] == true,
        )
    }

    #[track_caller]
    fn name(&mut self) -> String {
        let (who, failed) = self.call("who", &json!({}));
        assert!(!failed, "{who}");
        let name = who.lines().next().unwrap().strip_prefix("You are ");
        let name = name.and_then(|name| name.strip_suffix('.'));
        name.unwrap_or_else(|| panic!("{who}")).into()
    }

    /// The user sends a prompt. What bark says before it.
    #[track_caller]
    fn prompt(&mut self) -> Option<String> {
        let line = self.answer_to_a_prompt();
        line.get("text").map(|it| it.as_str().unwrap().into())
    }

    #[track_caller]
    fn answer_to_a_prompt(&mut self) -> Value {
        self.calls += 1;
        self.write(&json!({"prompt": self.calls}));
        let line = self.line();
        assert_eq!(line["answer"], self.calls, "{line}");
        line
    }

    /// One that bark did not start.
    fn has_a_turn(&mut self) {
        self.write(&json!({"wait": false, "turn": true}));
    }

    fn waits(&mut self, waits: bool) {
        self.write(&json!({"wait": waits}));
    }

    /// The line that wakes, and its number.
    #[track_caller]
    fn mail(&self) -> u64 {
        self.mail_within(LIMIT)
    }

    #[track_caller]
    fn mail_within(&self, limit: Duration) -> u64 {
        let line = self.line_within(limit);
        assert_eq!(line["line"], LINE, "{line}");
        line["mail"].as_u64().unwrap()
    }

    /// The program that waits for mail below it.
    fn waiter(&self) -> Option<Pid> {
        let own = self.child.id().to_string();
        let mut asks = Command::new("pgrep");
        asks.args(["-P", &own, "-f", " wait --session "]);
        let found = String::from_utf8(run(&mut asks).stdout).unwrap();
        Pid::from_raw(found.lines().next()?.parse().ok()?)
    }

    /// The plugin ends it.
    #[track_caller]
    fn closes(mut self) {
        drop(self.input.take());
        assert_eq!(ended(&mut self.child).code(), Some(0));
        assert_eq!(self.lines.recv_timeout(LIMIT).ok(), None);
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[test]
fn it_says_which_tools_bark_has_and_takes_no_mailbox() {
    let user = User::new();
    let ran = run(&mut user.command("tools"));
    assert!(ran.status.success(), "{ran:?}");
    let said = String::from_utf8(ran.stdout).unwrap();
    assert_eq!(said.lines().count(), 1);
    let said: Value = serde_json::from_str(&said).unwrap();
    assert_eq!(said["version"], 1);
    let instructions = said["instructions"].as_str().unwrap();
    assert!(instructions.contains("another agent"), "{instructions}");
    let tools = said["tools"].as_array().unwrap();
    let names: Vec<_> = tools
        .iter()
        .map(|it| it["name"].as_str().unwrap())
        .collect();
    for name in ["send", "inbox", "ack", "who", "rename"] {
        assert!(names.contains(&name), "{names:?}");
    }
    for tool in tools {
        assert!(
            tool["description"]
                .as_str()
                .is_some_and(|it| !it.is_empty())
        );
        assert_eq!(tool["input"]["type"], "object", "{tool}");
        // Its names in OpenCode are made of the namespace there.
        assert_eq!(tool.get("full_name"), None);
        // Nothing announces a second time what a call has listed.
        let unsure = tool.get("if_unsure").and_then(Value::as_str);
        assert_eq!(
            unsure.is_some_and(|it| it.contains("call `inbox` again")),
            tool["name"] == "inbox",
            "{tool}"
        );
    }
    // It did not even need a node.
    assert_eq!(user.place.nodes(), []);
}

/// Although all of them run in one folder and below one service.
#[test]
fn each_session_has_a_mailbox_of_its_own_and_gets_it_back() {
    let user = User::new();
    let mut one = user.window(A);
    let mut two = user.window(B);
    let (first, second) = (one.name(), two.name());
    assert_ne!(first, second);
    let sent = json!({"to": first, "text": "hello"});
    let (said, failed) = two.call("send", &sent);
    assert!(!failed, "{said}");
    one.closes();
    two.closes();

    // The other one first, and without a window.
    let mut two = user.starts(B, false);
    two.write(&json!({"version": 1, "wakes": false}));
    assert_eq!(two.line(), json!({"version": 1}));
    assert_eq!(two.name(), second);
    let mut one = user.window(A);
    assert_eq!(one.name(), first);
    let (inbox, _) = one.call("inbox", &json!({}));
    assert!(inbox.contains("hello"), "{inbox}");
    // Of others that wrote it: the plugin gives that to the model as it is.
    assert!(inbox.contains("Other agents wrote these texts"), "{inbox}");
}

/// The server that somebody added by hand has one mailbox for all sessions in a folder. No session gets that one once the plugin is
/// in, so setup says what waits there, before and after. It does not start a node for that.
#[test]
fn setup_says_which_mail_nobody_would_see_any_more() {
    let user = User::new();
    let root = user.config.path();
    write_program(&root.join("opencode"), "#!/bin/sh\necho opencode v2.6.7\n");
    let entry = json!({"type": "local", "command": [BARK, "mcp"]});
    let settings = json!({"mcp": {"servers": {"bark": entry}}}).to_string();
    fs::write(root.join("opencode.json"), settings).unwrap();
    let setup = |args: &[&str]| {
        let mut command = user.command("setup");
        let ran = run(command.args(args).env("PATH", root));
        assert!(ran.status.success(), "{ran:?}");
        String::from_utf8(ran.stdout).unwrap()
    };
    let is_said = |said: &str| said.contains("Mail still waits in");
    assert!(!is_said(&setup(&[])));
    assert_eq!(user.place.nodes(), []);

    let mut api = Other::new(&user.place);
    // One with a mailbox of its own, and one of another agent program. Their mail is not lost.
    let mut own = user.window(A);
    assert_eq!(own.name(), "web");
    api.send("SECRET");
    // Each below a process of its own, as an agent program is.
    let by_hand = |client: &str| {
        let mut command = Command::new("sh");
        command
            .args(["-c", "\"$0\" mcp; exit $?", BARK])
            .envs(user.place.environment());
        as_another(
            &mut command,
            &user.place.folders.data.with_file_name("here"),
        );
        let mut server = Server::run(command);
        server.initialize_as(json!({"name": client, "version": "1"}), "2025-11-25");
        server
    };
    fs::create_dir_all(user.place.folders.data.with_file_name("here")).unwrap();
    let mut pi = by_hand("pi");
    assert_eq!(pi.name(), "here");
    api.0.works("send", json!({"to": "here", "text": "SECRET"}));
    let mut shared = by_hand("opencode");
    assert_eq!(shared.name(), "here-2");
    assert!(!is_said(&setup(&[])));
    api.0
        .works("send", json!({"to": "here-2", "text": "SECRET"}));
    // Also when it has ended: then it waits there all the same.
    for _ in 0..2 {
        let plan = setup(&[]);
        let says = "\nMail still waits in here-2, a mailbox that all sessions of OpenCode in one folder have together. No session \
            sees it once the plugin is in. So first tell OpenCode in that folder: \"Read your bark inbox.\"\n";
        assert!(plan.contains(says), "{plan}");
        drop(shared.input.take());
        ended(&mut shared.child);
    }
    let said = setup(&["--write"]);
    let says = "Mail still waits in here-2, a mailbox that all sessions of OpenCode in one folder had together. No session sees it \
        any more: ask whoever sent it to send it again. `bark log` names them.\n";
    assert!(said.contains(says), "{said}");
    assert!(!is_said(&setup(&["--write"])));
}

/// It has it before it calls anything, so others can write to it.
#[test]
fn a_session_in_a_window_has_its_mailbox_at_once_and_another_with_its_first_call() {
    let user = User::new();
    let mut api = Other::new(&user.place);
    let mut other = user.starts(A, false);
    other.write(&json!({"version": 1, "wakes": false}));
    other.line();
    let _window = user.window(B);
    poll_until("web", || api.0.works("who", json!({})).contains("web"));
    let who = api.0.works("who", json!({}));
    assert!(!who.contains("web-2"), "{who}");
    assert_eq!(other.name(), "web-2");
}

#[test]
fn what_bark_refuses_is_said_to_be_refused() {
    let user = User::new();
    let mut session = user.window(A);
    let (said, failed) = session.call("send", &json!({"to": "nobody", "text": "hello"}));
    assert!(failed, "{said}");
    assert!(said.contains("nobody"), "{said}");
    // Neither a tool nor an input that bark knows.
    assert!(session.call("zebra", &json!({})).1);
    assert!(session.call("send", &json!({"zebra": 1})).1);
    // Nor what is no text at all.
    let input = session.input.as_mut().unwrap();
    input.write_all(b"{\"zebra\":\"\xff\xfe\"}\n").unwrap();
    // And lines of a later plugin are none of its business.
    for line in [
        json!({"zebra": 1}),
        json!([1]),
        json!({"told": 7}),
        json!({"cancel": 7}),
    ] {
        session.write(&line);
    }
    assert_eq!(session.name(), "web");
}

/// Who reads another version does nothing.
#[test]
fn with_a_plugin_of_another_version_it_ends_at_once() {
    let user = User::new();
    for first in ["{\"version\":2}", "{\"call\":1,\"tool\":\"who\"}", "zebra"] {
        let mut session = user.starts(A, true);
        writeln!(session.input.as_mut().unwrap(), "{first}").unwrap();
        assert_eq!(session.line(), json!({"version": 1}));
        assert_eq!(ended(&mut session.child).code(), Some(0), "{first}");
        session.is_silent(LIMIT.min(Duration::from_secs(1)));
    }
    assert_eq!(user.place.nodes(), []);
}

/// OpenCode closes its input, or was killed. Nothing stays of what it started.
#[test]
fn all_of_it_ends_with_the_plugin() {
    let user = User::new();
    let mut api = Other::new(&user.place);
    for is_killed in [false, true] {
        let mut session = user.window(A);
        session.waits(true);
        api.until("web is woken", true);
        if is_killed {
            session.child.kill().unwrap();
            session.child.wait().unwrap();
        } else {
            session.closes();
        }
        poll_until("web is gone", || {
            // One of the two lines that say so.
            sees(&mut api.0, "messages wait for them: web.")
        });
    }
}

/// Then the plugin starts another one, and says of the calls that nobody knows.
#[test]
fn it_ends_when_barks_server_does() {
    let user = User::new();
    let mut session = user.window(A);
    session.name();
    let own = session.child.id().to_string();
    let found = run(Command::new("pgrep").args(["-P", &own, "-f", " mcp$"]));
    let server: i32 = String::from_utf8(found.stdout)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    kill_process(Pid::from_raw(server).unwrap(), Signal::KILL).unwrap();
    assert_eq!(ended(&mut session.child).code(), Some(1));
}

#[test]
fn mail_becomes_a_line_and_is_told_once_the_session_has_it() {
    let user = User::new();
    let mut api = Other::new(&user.place);
    let mut session = user.window(A);
    assert_eq!(session.name(), "web");
    api.send("SECRET");
    // Not while the session is busy.
    session.is_silent(Duration::from_secs(1));
    session.waits(true);
    let mail = session.mail();
    session.write(&json!({"told": mail}));
    // One that has been told is not told again, and one that comes later is.
    session.waits(true);
    session.is_silent(Duration::from_secs(1));
    api.until("web is woken", true);
    api.send("SECRET");
    assert_eq!(session.mail(), mail + 1);
}

/// Also when waking is turned off: then this is all that tells of mail.
#[test]
fn before_a_prompt_the_session_hears_what_waits() {
    let user = User::new();
    user.switch("wake = false\n");
    let mut api = Other::new(&user.place);
    let mut session = user.window(A);
    assert_eq!(session.name(), "web");
    assert_eq!(session.prompt(), None);
    api.send("SECRET");
    let not_typed = "This line is from bark, and your user did not type it.";
    let unread =
        format!("bark: 1 unread from session api. The tool `inbox` lists them. {not_typed}");
    for _ in 0..2 {
        assert_eq!(session.prompt().as_ref(), Some(&unread));
    }
    // Once after each list, and then not for ten minutes.
    for _ in 0..2 {
        let (inbox, _) = session.call("inbox", &json!({}));
        assert!(inbox.contains("SECRET"), "{inbox}");
        let listed = "bark: 1 listed before, not acknowledged. If you do not know it, the tool `inbox` lists it again.";
        assert_eq!(session.prompt(), Some(format!("{listed} {not_typed}")));
        assert_eq!(session.prompt(), None);
    }
}

/// The node says it once. The plugin keeps `once` when it comes too late for a prompt, and nothing else.
#[test]
fn a_session_hears_its_new_name_before_a_prompt_and_apart_from_the_rest() {
    let user = User::new();
    let mut api = Other::new(&user.place);
    let mut old = user.window(A);
    assert_eq!(old.name(), "web");
    api.send("SECRET");
    old.closes();
    // Its server begins with another conversation, and only what waits for mail names the one that it goes on with.
    let folder = tempfile::tempdir().unwrap();
    let bark = folder.path().join("bark");
    write_program(
        &bark,
        &format!("#!/bin/sh\nBARK_CONVERSATION={B} exec '{BARK}' \"$@\"\n"),
    );
    let program = place::extension("opencode");
    let mut command = Command::new(&program);
    let like = user.command("session");
    command.arg("--bark").arg(&bark).arg("session");
    command.current_dir(like.get_current_dir().unwrap());
    for (name, value) in like.get_envs() {
        match value {
            Some(value) => command.env(name, value),
            None => command.env_remove(name),
        };
    }
    command
        .env("BARK_CONVERSATION", A)
        .env("BARK_WINDOW", "true");
    let mut session = Session::of(command);
    session.write(&json!({"version": 1}));
    assert_eq!(session.line(), json!({"version": 1}));
    assert_eq!(session.name(), "web-2");
    session.waits(true);
    session.mail();
    assert_eq!(session.name(), "web");

    let not_typed = "This line is from bark, and your user did not type it.";
    let named =
        "bark: you are web now. The conversation that you go on with had this mailbox before.";
    let unread = "bark: 1 unread from session api. The tool `inbox` lists them.";
    let said = session.answer_to_a_prompt();
    assert_eq!(said["text"], format!("{named} {unread} {not_typed}"));
    assert_eq!(said["once"], format!("{named} {not_typed}"));
    let said = session.answer_to_a_prompt();
    assert_eq!(said["text"], format!("{unread} {not_typed}"));
    assert_eq!(said.get("once"), None);
}

/// To ask at a prompt is what a hook does, and the node notes that hooks run where one asks. Here they still wake nobody.
#[test]
fn others_hear_the_same_of_a_session_that_is_not_woken_after_a_prompt() {
    let user = User::new();
    let mut api = Other::new(&user.place);
    let mut session = user.starts(A, false);
    session.write(&json!({"version": 1, "wakes": false}));
    session.line();
    assert_eq!(session.name(), "web");
    nothing_wakes(&mut api.0, "web");
    let before = api.0.works("who", json!({}));
    assert_eq!(session.prompt(), None);
    assert_eq!(api.0.works("who", json!({})), before);
}

/// The user waits for this answer. The next prompt has the mail, and nothing of this process is worse for it.
#[test]
fn a_prompt_gets_an_answer_also_while_the_node_hangs() {
    let user = User::new();
    let mut api = Other::new(&user.place);
    let mut session = user.window(A);
    assert_eq!(session.name(), "web");
    api.send("SECRET");
    let node = user.place.the_node();
    kill_process(node, Signal::STOP).unwrap();
    let begun = Instant::now();
    let said = session.prompt();
    let took = begun.elapsed();
    kill_process(node, Signal::CONT).unwrap();
    assert_eq!(said, None);
    assert!(took < Duration::from_secs(8), "{took:?}");
    assert!(session.prompt().is_some_and(|it| it.contains("1 unread")));
}

/// The mail and the word to stop have crossed. The session was not woken for it, so that is no try either.
#[test]
fn mail_without_an_answer_comes_again_with_the_next_wait() {
    let user = User::new();
    let mut api = Other::new(&user.place);
    let mut session = user.window(A);
    assert_eq!(session.name(), "web");
    api.send("SECRET");
    for _ in 0..5 {
        session.waits(true);
        session.mail();
        session.waits(false);
    }
    session.waits(true);
    let mail = session.mail();
    session.write(&json!({"told": mail}));
}

#[test]
fn it_waits_only_while_its_user_wants_that() {
    let user = User::new();
    let mut api = Other::new(&user.place);
    let mut session = user.window(A);
    user.switch("wake = false\n");
    session.waits(true);
    assert_eq!(session.line(), json!({"off": true}));
    user.switch("wake = true\n");
    // The plugin asks anew.
    session.waits(false);
    session.waits(true);
    api.until("web is woken", true);
    user.switch("wake = false\n");
    api.send("SECRET");
    assert_eq!(session.line(), json!({"off": true}));
}

/// Of a session without a window others hear at once that nothing wakes it, until something does.
#[test]
fn of_a_session_that_is_not_woken_others_hear_so() {
    let user = User::new();
    let mut api = Other::new(&user.place);
    let mut session = user.starts(A, false);
    session.write(&json!({"version": 1, "wakes": false}));
    session.line();
    assert_eq!(session.name(), "web");
    nothing_wakes(&mut api.0, "web");
    // A window has it by now.
    session.waits(true);
    api.until("web is woken", true);
}

/// Also of one in a window, which has its mailbox before it calls anything. Else they would hear a minute later that hooks
/// are missing there, and what to do about that.
#[test]
fn of_a_window_that_is_not_woken_others_hear_so_before_its_first_call() {
    let user = User::new();
    let mut api = Other::new(&user.place);
    let mut session = user.starts(A, true);
    session.write(&json!({"version": 1, "wakes": false}));
    session.line();
    nothing_wakes(&mut api.0, "web");
    session.waits(true);
    api.until("web is woken", true);
}

/// As while bark is updated. The session goes on, with its calls, and is woken once the program is there again.
#[test]
fn a_program_that_is_gone_for_a_moment_ends_no_session() {
    let user = User::new();
    let mut api = Other::new(&user.place);
    let programs = place::beside(&["opencode"]);
    let program = programs.path().join("bark-opencode");
    let mut command = user.command_of(&program, "session");
    command
        .env("BARK_CONVERSATION", A)
        .env("BARK_WINDOW", "true");
    let mut session = Session::of(command);
    session.write(&json!({"version": 1}));
    assert_eq!(session.line(), json!({"version": 1}));
    assert_eq!(session.name(), "web");
    let away = programs.path().join("away");
    fs::rename(&program, &away).unwrap();
    session.waits(true);
    session.is_silent(Duration::from_millis(500));
    assert_eq!(session.name(), "web");
    fs::rename(&away, &program).unwrap();
    api.until("web is woken", true);
    api.send("SECRET");
    session.mail();
}

/// The net below the plugin: each line may be a turn that somebody pays for.
#[test]
fn whoever_waits_again_without_a_word_about_the_last_line_gets_it_only_after_a_minute() {
    let user = User::new();
    let mut api = Other::new(&user.place);
    let mut session = user.window(A);
    assert_eq!(session.name(), "web");
    api.send("SECRET");
    session.waits(true);
    session.mail();
    session.waits(true);
    session.is_silent(Duration::from_secs(3));
}

/// OpenCode does not take the line. A turn may have come of it all the same, and that costs: so there is a minute between
/// two times, and the third is the last. The count goes on over each program that waits.
#[test]
#[ignore = "it takes two minutes"]
fn a_line_that_is_not_taken_is_tried_three_times_over_all_that_wait() {
    let user = User::new();
    let mut api = Other::new(&user.place);
    let mut session = user.window(A);
    assert_eq!(session.name(), "web");
    api.send("SECRET");
    let mut last: Option<Instant> = None;
    for _ in 0..3 {
        session.waits(true);
        let mail = if let Some(last) = last {
            // The one that waits now is killed, and another one takes its place.
            poll_until("one waits", || session.waiter().is_some());
            kill_process(session.waiter().unwrap(), Signal::KILL).unwrap();
            let mail = session.mail_within(MINUTE + LIMIT);
            assert!(last.elapsed() >= MINUTE, "{:?}", last.elapsed());
            mail
        } else {
            session.mail()
        };
        // Before the answer: the minute begins when that is read, which may be at once.
        last = Some(Instant::now());
        session.write(&json!({"told": mail, "failed": true}));
    }
    // Others hear that it is not woken any more, and nothing counts as told: neither that mail nor what comes now.
    session.waits(true);
    session.is_silent(MINUTE + Duration::from_secs(2));
    nothing_wakes(&mut api.0, "web");
    api.send("SECRET");
    session.is_silent(Duration::from_secs(2));
    // A turn that bark did not start begins it anew.
    session.has_a_turn();
    session.waits(true);
    let line = session.line();
    let two = LINE.replace("1 new from session api", "2 new from session api (2)");
    assert_eq!(line["line"], two);
    session.write(&json!({"told": line["mail"]}));
    session.waits(true);
    api.until("web is woken", true);
}

/// The plugin says so also when it has not waited since that line. The count begins anew with that, and not only once it was
/// enough: else the third line in a row would stop the waking right after a turn of the user.
#[test]
fn a_turn_of_the_user_after_a_line_that_failed_begins_the_count_anew() {
    let user = User::new();
    let mut api = Other::new(&user.place);
    let mut session = user.window(A);
    assert_eq!(session.name(), "web");
    api.send("SECRET");
    session.waits(true);
    for _ in 0..4 {
        let mail = session.mail();
        session.write(&json!({"told": mail, "failed": true}));
        session.has_a_turn();
        session.waits(true);
    }
    session.mail();
}

/// As when no window shows the session for a moment. That happens with nobody there, and must cost no turn.
#[test]
fn a_session_that_may_not_be_woken_for_a_while_keeps_its_count() {
    let user = User::new();
    let mut api = Other::new(&user.place);
    let mut session = user.window(A);
    assert_eq!(session.name(), "web");
    api.send("SECRET");
    session.waits(true);
    let mail = session.mail();
    session.write(&json!({"told": mail, "failed": true}));
    session.waits(false);
    session.waits(true);
    session.is_silent(Duration::from_secs(3));
}

/// A busy computer, or a disk that hangs: the session has each line, and the node hears so only a while later. No word is lost
/// then, so none is tried again, and the next mail is new.
#[test]
fn a_node_that_hears_late_holds_back_no_mail() {
    let user = User::new();
    let mut api = Other::new(&user.place);
    let mut session = user.window(A);
    assert_eq!(session.name(), "web");
    let node = user.place.the_node();
    session.waits(true);
    for _ in 0..3 {
        api.send("SECRET");
        let mail = session.mail();
        kill_process(node, Signal::STOP).unwrap();
        session.write(&json!({"told": mail}));
        session.waits(true);
        std::thread::sleep(Duration::from_secs(12));
        kill_process(node, Signal::CONT).unwrap();
        api.until("web is woken", true);
    }
    api.send("SECRET");
    session.mail();
}

/// It does not wait for the word then, which may take a minute.
#[test]
fn it_ends_with_the_plugin_also_while_the_node_hangs() {
    let user = User::new();
    let mut api = Other::new(&user.place);
    let mut session = user.window(A);
    assert_eq!(session.name(), "web");
    session.waits(true);
    api.send("SECRET");
    let mail = session.mail();
    let node = user.place.the_node();
    kill_process(node, Signal::STOP).unwrap();
    session.write(&json!({"told": mail}));
    std::thread::sleep(Duration::from_millis(300));
    let begun = Instant::now();
    drop(session.input.take());
    let code = ended(&mut session.child).code();
    let took = begun.elapsed();
    kill_process(node, Signal::CONT).unwrap();
    assert_eq!(code, Some(0));
    assert!(took < Duration::from_secs(8), "{took:?}");
}

/// A call is under way, and the node hears of all this only later. What others have sent to the session is still there.
#[test]
fn the_next_process_of_a_session_has_its_mailbox_while_the_node_hangs() {
    for how in [
        "the last one has ended",
        "the plugin has closed the last one, which still ends",
        "OpenCode was started again, and the last one still ends",
        "the last one was killed, and its server still ends",
    ] {
        let is_new_opencode = how.starts_with("OpenCode");
        let user = User::new();
        let mut api = Other::new(&user.place);
        let mut last = match is_new_opencode {
            true => user.window_of_another_opencode(A),
            false => user.window(A),
        };
        assert_eq!(last.name(), "web");
        api.send("SECRET");
        let node = user.place.the_node();
        kill_process(node, Signal::STOP).unwrap();
        let was_killed = how.contains("killed");
        // The second one waits in bark's server until the first one is done. By then the mailbox may be that of the next one.
        for call in [100, 101] {
            last.write(&json!({"call": call, "tool": "inbox", "input": {}}));
        }
        std::thread::sleep(Duration::from_millis(300));
        if is_new_opencode || was_killed {
            last.child.kill().unwrap();
        }
        drop(last.input.take());
        if !how.ends_with("still ends") {
            ended(&mut last.child);
        }
        let mut next = user.window(A);
        next.write(&json!({"call": 1, "tool": "who", "input": {}}));
        std::thread::sleep(Duration::from_millis(300));
        kill_process(node, Signal::CONT).unwrap();
        next.calls = 1;
        let who = next.line();
        let who = who["text"].as_str().unwrap();
        assert!(who.starts_with("You are web."), "{how}: {who}");
        let (inbox, _) = next.call("inbox", &json!({}));
        assert!(inbox.contains("SECRET"), "{how}: {inbox}");
        // Nor has the last one got another mailbox before its end.
        ended(&mut last.child);
        if was_killed {
            // Nobody hears of the end of its server. It takes five seconds at most.
            std::thread::sleep(Duration::from_secs(6));
        }
        let (who, _) = next.call("who", &json!({}));
        assert!(!who.contains("web-2"), "{how}: {who}");
    }
}

/// Then the node hears of it only after its end, or after the end of what started it. Something of it may still run.
#[test]
fn a_process_that_came_and_ended_while_the_node_hung_leaves_the_mailbox_to_the_next_one() {
    for how in ["closed", "killed", "its OpenCode was killed"] {
        let user = User::new();
        let _api = Other::new(&user.place);
        let node = user.place.the_node();
        kill_process(node, Signal::STOP).unwrap();
        let mut last = match how {
            "its OpenCode was killed" => user.window_of_another_opencode(A),
            _ => user.window(A),
        };
        std::thread::sleep(Duration::from_millis(300));
        match how {
            "closed" => drop(last.input.take()),
            _ => last.child.kill().unwrap(),
        }
        ended(&mut last.child);
        let mut next = user.window(A);
        std::thread::sleep(Duration::from_millis(300));
        kill_process(node, Signal::CONT).unwrap();
        assert_eq!(next.name(), "web", "{how}");
    }
}

/// Nobody has closed the last one, as when it hangs. The mail is for the next one, which waits for it.
#[test]
fn the_next_process_of_a_session_is_woken_and_not_the_last_one() {
    let user = User::new();
    let mut api = Other::new(&user.place);
    let mut last = user.window(A);
    assert_eq!(last.name(), "web");
    last.waits(true);
    api.until("web is woken", true);
    let mut next = user.window(A);
    assert_eq!(next.name(), "web");
    next.waits(true);
    api.until("web is woken", true);
    api.send("SECRET");
    let mail = next.mail();
    next.write(&json!({"told": mail}));
    assert!(next.call("inbox", &json!({})).0.contains("SECRET"));
    last.is_silent(Duration::from_secs(1));
    let (said, failed) = last.call("inbox", &json!({}));
    assert!(
        failed && said.starts_with("Another session has your mailbox now"),
        "{said}"
    );
    assert_eq!(next.name(), "web");
}

#[test]
#[ignore = "it takes a minute"]
fn the_count_goes_on_when_the_node_was_started_again() {
    let user = User::new();
    let mut api = Other::new(&user.place);
    let mut session = user.window(A);
    assert_eq!(session.name(), "web");
    api.send("SECRET");
    session.waits(true);
    let mail = session.mail();
    let last = Instant::now();
    session.write(&json!({"told": mail, "failed": true}));
    user.place.kill();
    session.waits(true);
    session.mail_within(MINUTE + LIMIT);
    assert!(last.elapsed() >= MINUTE, "{:?}", last.elapsed());
}

/// The session has had the line, and the node ends before it hears so. The next node tells of the same mail, and each
/// time is a turn: so that is a try too, until the node has heard.
#[test]
#[ignore = "it takes a minute"]
fn mail_of_which_the_node_did_not_hear_that_it_was_told_comes_again_only_after_a_minute() {
    let user = User::new();
    let mut api = Other::new(&user.place);
    let mut session = user.window(A);
    assert_eq!(session.name(), "web");
    api.send("SECRET");
    session.waits(true);
    let mail = session.mail();
    user.place.kill();
    let last = Instant::now();
    session.write(&json!({"told": mail}));
    session.waits(true);
    let mail = session.mail_within(MINUTE + LIMIT);
    assert!(last.elapsed() >= MINUTE, "{:?}", last.elapsed());
    // Now it hears, and what comes then is not held back.
    session.write(&json!({"told": mail}));
    session.waits(true);
    session.is_silent(Duration::from_secs(1));
    api.send("SECRET");
    session.mail();
}
