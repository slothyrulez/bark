//! A stand-in for the extension of an agent program that wakes sessions. It lies next to a bark of its own, as
//! an extension does, and says what reached it.
#![allow(dead_code, reason = "each test file uses a part of it")]

use std::fs;
use std::path::PathBuf;
use std::process::Command;

use bark_testkit::process::write_program;
use rustix::process::{Pid, test_kill_process};
use serde_json::{Value, json};
use tempfile::TempDir;

use crate::place::{Place, beside};
use crate::server::{Server, as_another};

/// The conversation that the calls of a session name, as Codex names its own.
pub const THREAD: &str = "01a2a98a-1401-72b2-8781-e1867bc7a7ec";

/// It says which one it is as an extension does. Every other run is a line in `asked`. How it ends is in a
/// file with the name of the question: `ask` for `wake --ask`, `wake` for `wake`. While `hangs` is there, a
/// `wake` does not end: it starts a child that does not end either, and waits for it. While `holds` is there, one waits
/// with how it ends, which it has read by then. `slow-version` and `slow-ask` make it miss that question once, by being
/// slower than bark waits. Those two questions are noted last, so one that bark gave up on is not among them, also when
/// the computer was too busy for it.
const PROGRAM: &str = r#"#!/bin/sh
here=${0%/*}
slow() {
    if [ -e "$here/slow-$1" ]; then
        rm "$here/slow-$1"
        sleep 60
    fi
}
if [ "$1" = --version ]; then
    slow version
    cat "$here/version"
    echo version >> "$here/versions"
    exit 0
fi
if [ "$3 $4" = "wake --ask" ]; then
    slow ask
    read -r code < "$here/ask"
    echo "$*" >> "$here/asked"
    exit "$code"
fi
echo "$*" >> "$here/asked"
case "$3" in
    wake)
        if [ -e "$here/hangs" ]; then
            echo "$$" > "$here/pid"
            sleep 120
        fi
        read -r code < "$here/wake"
        if [ -e "$here/holds" ]; then
            echo > "$here/held"
            while [ -e "$here/holds" ]; do sleep 0.1; done
        fi
        echo "$code" >> "$here/woke"
        exit "$code" ;;
esac
exit 2
"#;

pub struct StandIn {
    folder: TempDir,
    agent: &'static str,
}

impl StandIn {
    /// For the agent program that bark calls so. It wakes, until a test says otherwise.
    pub fn new(agent: &'static str) -> Self {
        let it = Self {
            folder: beside(&[]),
            agent,
        };
        it.says_it_is(&format!("bark-{agent} 0.2.0\nbark extension 1\n"));
        it.ends("ask", 0);
        it.ends("wake", 0);
        write_program(&it.file(&format!("bark-{agent}")), PROGRAM);
        it
    }

    fn file(&self, name: &str) -> PathBuf {
        self.folder.path().join(name)
    }

    /// The bark that it lies next to.
    pub fn bark(&self) -> PathBuf {
        self.file("bark")
    }

    /// What it prints for `--version`.
    pub fn says_it_is(&self, version: &str) {
        fs::write(self.file("version"), version).unwrap();
    }

    /// With what `ask` or `wake` ends from now on.
    pub fn ends(&self, question: &str, code: u8) {
        fs::write(self.file(question), format!("{code}\n")).unwrap();
    }

    /// The next `version` or `ask` takes longer than bark waits for it, and the ones after it do not.
    pub fn is_slow_once(&self, question: &str) {
        fs::write(self.file(&format!("slow-{question}")), "").unwrap();
    }

    /// Whether it still has to be.
    pub fn will_be_slow(&self, question: &str) -> bool {
        self.file(&format!("slow-{question}")).exists()
    }

    /// Whether a `wake` ends at all.
    pub fn hangs(&self, hangs: bool) {
        match hangs {
            true => fs::write(self.file("hangs"), "").unwrap(),
            false => fs::remove_file(self.file("hangs")).unwrap(),
        }
    }

    /// The next `wake` ends as it is set now, and not before `lets_go`.
    pub fn holds(&self) {
        fs::write(self.file("holds"), "").unwrap();
    }

    /// Whether one waits for that.
    pub fn is_held(&self) -> bool {
        self.file("held").exists()
    }

    pub fn lets_go(&self) {
        fs::remove_file(self.file("holds")).unwrap();
    }

    /// The `wake` that hangs, once it has started.
    pub fn hanging(&self) -> Option<Pid> {
        let pid = fs::read_to_string(self.file("pid")).ok()?;
        Pid::from_raw(pid.trim().parse().ok()?)
    }

    /// Whether that process, or one that it started, is still there.
    pub fn still_hangs(&self) -> bool {
        let pid = self.hanging().unwrap();
        test_kill_process(pid).is_ok() || rustix::process::test_kill_process_group(pid).is_ok()
    }

    /// With what each `wake` ended. A test that changes that waits for this first: `asked` tells of a `wake` that
    /// may not have looked yet.
    pub fn woke(&self) -> Vec<String> {
        let woke = fs::read_to_string(self.file("woke")).unwrap_or_default();
        woke.lines().map(str::to_owned).collect()
    }

    /// What it was started with, one line for each time, without the times that asked which one it is.
    pub fn asked(&self) -> Vec<String> {
        let asked = fs::read_to_string(self.file("asked")).unwrap_or_default();
        asked.lines().map(str::to_owned).collect()
    }

    /// How often it was asked which one it is.
    pub fn versions(&self) -> usize {
        let asked = fs::read_to_string(self.file("versions")).unwrap_or_default();
        asked.lines().count()
    }

    /// What `question` reaches it as, with this conversation.
    pub fn got(&self, question: &str, thread: Option<&str>) -> String {
        let thread = thread.map_or(String::new(), |thread| format!(" --thread {thread}"));
        format!("--bark {} {question}{thread}", self.bark().display())
    }

    /// A session of the agent program, in a folder `here`: the `bark mcp` next to this, after the handshake
    /// in which the agent program says that it is `client`.
    pub fn session(&self, place: &Place, client: &str) -> Server {
        let mut server = Server::another_of(&self.bark(), place);
        server.initialize_as(json!({"name": client, "version": "0.180.0"}), "2025-11-25");
        server
    }

    /// The same, started by a Claude Code in an editor, or as one: it has the variable that says so.
    pub fn session_in_an_editor(&self, place: &Place, client: &str) -> Server {
        let folder = place.folders.data.with_file_name("here");
        fs::create_dir_all(&folder).unwrap();
        let mut command = Command::new(self.bark());
        command.arg("mcp").envs(place.environment());
        as_another(&mut command, &folder).env("CLAUDE_CODE_ENTRYPOINT", "sdk-ts");
        let mut server = Server::run(command);
        server.initialize_as(json!({"name": client, "version": "0.180.0"}), "2025-11-25");
        server
    }

    /// The same with the folder of another stand-in as its `PATH`.
    pub fn session_with(&self, place: &Place, client: &str, on_path: &Self) -> Server {
        let folder = place.folders.data.with_file_name("here");
        fs::create_dir_all(&folder).unwrap();
        let mut command = Command::new(self.bark());
        command.arg("mcp").envs(place.environment());
        command.env("PATH", on_path.folder.path());
        as_another(&mut command, &folder);
        let mut server = Server::run(command);
        server.initialize_as(json!({"name": client, "version": "0.180.0"}), "2025-11-25");
        server
    }
}

/// A tool call that names its conversation, as those of Codex do.
pub fn call(tool: &str, arguments: &Value, thread: Option<&str>) -> Value {
    let mut call = json!({"name": tool, "arguments": arguments});
    if let Some(thread) = thread {
        call["_meta"] = json!({"threadId": thread, "sessionId": thread});
    }
    call
}

/// Makes that call with the id 77, and does not wait for the answer.
pub fn begins(server: &mut Server, tool: &str, arguments: &Value) {
    let call = call(tool, arguments, Some(THREAD));
    let call = json!({"jsonrpc": "2.0", "id": 77, "method": "tools/call", "params": call});
    server.write(&call.to_string());
}

/// Makes that call, and gives what the tool says. It must not be an error.
pub fn calls(server: &mut Server, tool: &str, arguments: &Value, thread: Option<&str>) -> String {
    let (text, failed) = server.made(call(tool, arguments, thread));
    assert!(!failed, "{text}");
    text
}
