//! `bark mcp` as Claude Code uses it: a process that reads and writes one JSON message per line.
#![allow(dead_code, reason = "each test file uses a part of it")]

use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::time::Instant;

use bark_testkit::process::{LIMIT, ended};
use bark_testkit::wait::{DEADLINE, INTERVAL, poll_until_for};
use serde_json::{Value, json};

use crate::place::{BARK, Place};

/// Gives it what Claude Code gives to an MCP server, and nothing of the session that runs the tests.
pub fn as_claude<'a>(command: &'a mut Command, entry: &str, folder: &str) -> &'a mut Command {
    command
        .env("CLAUDE_CODE_ENTRYPOINT", entry)
        .env("CLAUDE_PROJECT_DIR", folder)
        .env_remove("CLAUDE_CODE_SESSION_ID")
        .env_remove("CLAUDE_JOB_DIR")
        .env_remove("BARK_CONVERSATION")
        .env_remove("BARK_WINDOW")
        .env_remove("BARK_SESSION_STARTER")
}

/// As an agent program that is not Claude Code starts it: in the folder where it works, with nothing of
/// the session that runs the tests.
pub fn as_another<'a>(command: &'a mut Command, folder: &Path) -> &'a mut Command {
    command
        .env_remove("CLAUDE_CODE_ENTRYPOINT")
        .env_remove("CLAUDE_PROJECT_DIR")
        .env_remove("CLAUDE_CODE_SESSION_ID")
        .env_remove("CLAUDE_JOB_DIR")
        .env_remove("BARK_CONVERSATION")
        .env_remove("BARK_WINDOW")
        .env_remove("BARK_SESSION_STARTER")
        .current_dir(folder)
}

pub struct Server {
    pub child: Child,
    pub input: Option<ChildStdin>,
    lines: Receiver<String>,
    asked: u64,
}

impl Server {
    pub fn start(place: &Place, folder: &str) -> Self {
        Self::start_as("cli", place, folder)
    }

    /// `entry` is how Claude Code itself was started.
    pub fn start_as(entry: &str, place: &Place, folder: &str) -> Self {
        let mut command = Command::new(BARK);
        command.arg("mcp").envs(place.environment());
        as_claude(&mut command, entry, folder);
        Self::run(command)
    }

    /// As another agent program than Claude Code starts it, in a folder `here`, before the handshake.
    pub fn another(place: &Place) -> Self {
        Self::another_of(Path::new(BARK), place)
    }

    /// The same with the bark at another path.
    pub fn another_of(bark: &Path, place: &Place) -> Self {
        let folder = place.folders.data.with_file_name("here");
        std::fs::create_dir_all(&folder).unwrap();
        let mut command = Command::new(bark);
        command.arg("mcp").envs(place.environment());
        as_another(&mut command, &folder);
        Self::run(command)
    }

    /// As far as a session is before its first tool call.
    pub fn session(command: Command) -> Self {
        let mut server = Self::run(command);
        server.initialize("2025-11-25");
        server
    }

    /// Of this process, which stands for a window that starts one MCP server after another.
    pub fn of_this_window(place: &Place, folder: &str, entry: &str, conversation: &str) -> Self {
        let mut command = Command::new(BARK);
        command.arg("mcp");
        Self::resumed(command, place, folder, entry, conversation)
    }

    /// Of a process of its own, as each Claude Code is.
    pub fn of_another_window(place: &Place, folder: &str, entry: &str, conversation: &str) -> Self {
        let mut command = Command::new("sh");
        command.args(["-c", "\"$0\" mcp; exit", BARK]);
        Self::resumed(command, place, folder, entry, conversation)
    }

    fn resumed(
        mut command: Command,
        place: &Place,
        folder: &str,
        entry: &str,
        conversation: &str,
    ) -> Self {
        command.envs(place.environment());
        as_claude(&mut command, entry, folder).env("CLAUDE_CODE_SESSION_ID", conversation);
        Self::session(command)
    }

    pub fn end(mut self) {
        drop(self.input.take());
        ended(&mut self.child);
    }

    pub fn run(mut command: Command) -> Self {
        command.stdin(Stdio::piped()).stdout(Stdio::piped());
        let mut child = command.spawn().unwrap();
        let input = child.stdin.take();
        let output = BufReader::new(child.stdout.take().unwrap());
        // On a thread of its own, so that `line` can give up.
        let (sender, lines) = channel();
        std::thread::spawn(move || {
            for line in output.lines().map_while(Result::ok) {
                if sender.send(line).is_err() {
                    break;
                }
            }
        });
        Self {
            child,
            input,
            lines,
            asked: 0,
        }
    }

    /// As far as a session is before its first tool call.
    pub fn ready(place: &Place, folder: &str) -> Self {
        let mut server = Self::start(place, folder);
        let agreed = server.initialize("2025-11-25");
        assert_eq!(
            agreed["result"]["protocolVersion"], "2025-11-25",
            "{agreed}"
        );
        server
    }

    pub fn write(&mut self, message: &str) {
        writeln!(self.input.as_mut().unwrap(), "{message}").unwrap();
    }

    /// The next one it writes.
    pub fn line(&mut self) -> String {
        match self.lines.recv_timeout(LIMIT) {
            Ok(line) => line,
            Err(RecvTimeoutError::Timeout) => panic!("`bark mcp` wrote nothing for {LIMIT:?}"),
            Err(RecvTimeoutError::Disconnected) => panic!("`bark mcp` writes nothing any more"),
        }
    }

    pub fn replay(&mut self, request: &str) -> Value {
        self.write(request);
        let line = self.line();
        serde_json::from_str(&line).unwrap_or_else(|_| panic!("{line:?}"))
    }

    pub fn ask(&mut self, method: &str, params: Value) -> Value {
        self.asked += 1;
        let id = self.asked;
        let request = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
        let reply = self.replay(&request.to_string());
        assert_eq!(reply["id"], id, "{reply}");
        reply
    }

    pub fn initialize(&mut self, version: &str) -> Value {
        self.initialize_as(
            json!({"name": "claude-code", "version": "2.1.353"}),
            version,
        )
    }

    /// `client` is what the agent program says about itself.
    pub fn initialize_as(&mut self, client: Value, version: &str) -> Value {
        let params = json!({
            "protocolVersion": version,
            "capabilities": {"roots": {}, "elicitation": {}},
            "clientInfo": client,
        });
        let agreed = self.ask("initialize", params);
        self.write(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#);
        agreed
    }

    /// What a tool says, and whether it is an error.
    pub fn call(&mut self, tool: &str, arguments: Value) -> (String, bool) {
        self.made(json!({"name": tool, "arguments": arguments}))
    }

    /// The same for a call with more in it.
    pub fn made(&mut self, call: Value) -> (String, bool) {
        let reply = self.ask("tools/call", call);
        let result = &reply["result"];
        let text = result["content"][0]["text"].as_str();
        let text = text.unwrap_or_else(|| panic!("{reply}"));
        (text.into(), result["isError"] == true)
    }

    pub fn works(&mut self, tool: &str, arguments: Value) -> String {
        let (text, failed) = self.call(tool, arguments);
        assert!(!failed, "{text}");
        match tool {
            "who" => without_ids(&text),
            _ => text,
        }
    }

    pub fn fails(&mut self, tool: &str, arguments: Value) -> String {
        let (text, failed) = self.call(tool, arguments);
        assert!(failed, "{text}");
        text
    }

    pub fn inbox(&mut self) -> Value {
        let text = self.works("inbox", json!({}));
        serde_json::from_str(&text).unwrap_or(Value::Null)
    }

    pub fn name(&mut self) -> String {
        let text = self.works("who", json!({}));
        let name = text.lines().next().unwrap().strip_prefix("You are ");
        let name = name.and_then(|name| name.strip_suffix('.'));
        name.unwrap_or_else(|| panic!("{text}")).into()
    }
}

/// What `who` says but for the ids, which are others in each run.
pub fn without_ids(who: &str) -> String {
    let lines = who
        .lines()
        .filter(|line| !line.starts_with("The id of your mailbox is "));
    let lines = lines.map(|line| {
        let mut parts = line.split(" (id ");
        let first = parts.next().unwrap_or_default().to_owned();
        parts.fold(first, |all, part| all + part.split_once(')').unwrap().1)
    });
    lines.collect::<Vec<_>>().join("\n")
}

/// Whether the session sees this about the others.
pub fn sees(session: &mut Server, what: &str) -> bool {
    session.works("who", json!({})).contains(what)
}

/// Waits until it does. If that does not come, the test says what the session saw instead.
fn sees_at_last(session: &mut Server, line: &str) {
    let until = Instant::now() + DEADLINE;
    loop {
        let who = session.works("who", json!({}));
        if who.contains(line) {
            return;
        }
        assert!(Instant::now() < until, "no {line:?} in: {who}");
        std::thread::sleep(INTERVAL);
    }
}

/// Waits until the session sees that a message would wake `names`, and no other.
pub fn listens(session: &mut Server, names: &str) {
    sees_at_last(session, &format!("Your message wakes: {names}."));
}

/// Waits until the session sees that `names` run, and a message would not wake them.
pub fn only_runs(session: &mut Server, names: &str) {
    sees_at_last(session, &format!("Running, sees a message later: {names}."));
}

/// Waits until the session sees that nothing wakes `names`.
pub fn nothing_wakes(session: &mut Server, names: &str) {
    let never = "Nothing wakes these, they see a message when they call `inbox`";
    sees_at_last(session, &format!("{never}: {names}."));
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// From a session that this test did not start, so that it has another process.
pub struct Other(pub Server);

impl Other {
    pub fn new(place: &Place) -> Self {
        let mut command = Command::new("sh");
        command
            .args(["-c", "\"$0\" mcp; exit $?", BARK])
            .envs(place.environment());
        as_claude(&mut command, "cli", "/src/api");
        let mut server = Server::session(command);
        assert_eq!(server.name(), "api");
        Self(server)
    }

    pub fn send(&mut self, text: &str) {
        self.0.works("send", json!({"to": "web", "text": text}));
    }

    pub fn until_web_listens(&mut self) {
        self.until("web is woken", true);
    }

    /// Whether a message wakes the session `web`.
    pub fn until(&mut self, what: &str, wakes: bool) {
        // After a kill its hook asks again after 1, 2 and 4 seconds, and a busy computer needs them all.
        poll_until_for(what, LIMIT, || {
            sees(&mut self.0, "Your message wakes: web.") == wakes
        });
    }
}

impl Drop for Other {
    /// The shell would go before its child.
    fn drop(&mut self) {
        drop(self.0.input.take());
        if std::thread::panicking() {
            let _ = self.0.child.kill();
        }
        ended(&mut self.0.child);
    }
}

/// `bark test` for this session.
pub fn test_of(place: &Place, name: &str) -> Command {
    let mut command = Command::new(BARK);
    command.args(["test", name]).envs(place.environment());
    command.stdout(Stdio::piped()).stderr(Stdio::piped());
    command
}
