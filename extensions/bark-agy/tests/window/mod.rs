//! A window of Antigravity, for the tests of what runs in one: a node in folders of its own, the server of the
//! window, and the hook.

#![allow(dead_code, reason = "each test file uses a part of it")]

use std::fs;
use std::io::{BufRead as _, BufReader, Write as _};
use std::os::unix::fs::DirBuilderExt as _;
use std::os::unix::process::CommandExt as _;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Output, Stdio};
use std::sync::OnceLock;
use std::sync::mpsc::{Receiver, channel};

use bark_client::{Client, Folders, Reply, Request};
use bark_testkit::process::{LIMIT, output};
use bark_testkit::wait::poll_until;
use serde_json::{Value, json};
use tempfile::TempDir;

pub const PROGRAM: &str = env!("CARGO_BIN_EXE_bark-agy");

pub const NOTHING: &str = "{}\n";

/// The conversation that the user started.
pub const ROOT: &str = "ec33ebf9-0cba-4100-8142-c61503f6c587";

/// The bark that gives these tests a node and a server. Cargo builds it only with `--workspace`, and otherwise
/// leaves an old one there, or none. It is looked at once.
pub fn bark() -> &'static Path {
    static BARK: OnceLock<PathBuf> = OnceLock::new();
    BARK.get_or_init(fresh)
}

fn fresh() -> PathBuf {
    let why = "run the tests with --workspace";
    let program = Path::new(PROGRAM).with_file_name("bark");
    let changed = |file: &Path| fs::metadata(file).and_then(|it| it.modified());
    let built = changed(&program).unwrap_or_else(|_| panic!("bark is not built: {why}"));
    let made_of = [
        "bark",
        "bark-client",
        "bark-link",
        "bark-node",
        "bark-proto",
        "bark-store",
    ];
    let source = |name: &&str| {
        bark_testkit::repository()
            .join("crates")
            .join(name)
            .join("src")
    };
    let mut folders: Vec<_> = made_of.iter().map(source).collect();
    while let Some(folder) = folders.pop() {
        for file in fs::read_dir(folder).unwrap() {
            let file = file.unwrap().path();
            if file.is_dir() {
                folders.push(file);
            } else if file.extension().is_some_and(|it| it == "rs") {
                let newer = changed(&file).unwrap() > built;
                assert!(!newer, "bark is older than {}: {why}", file.display());
            }
        }
    }
    program
}

/// Folders for a node of its own. The node ends with the test.
pub struct Place {
    pub folders: Folders,
    pub node: Option<Child>,
    root: TempDir,
}

impl Place {
    pub fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let folders = Folders {
            config: root.path().join("config"),
            data: root.path().join("data"),
            runtime: root.path().join("run"),
        };
        let private = |name: &str, mode| {
            let mut folder = fs::DirBuilder::new();
            folder.mode(mode).create(root.path().join(name)).unwrap();
        };
        // Nobody can write to the temporary folder: the database would put whole messages there.
        private("closed", 0o500);
        for name in ["config", "home", "web", "api"] {
            private(name, 0o700);
        }
        Self {
            folders,
            node: None,
            root,
        }
    }

    /// With a node that answers.
    pub fn with_node() -> Self {
        let mut place = Self::new();
        place.start();
        place
    }

    /// In the foreground, as a service would run it. In a process group of its own, because a test may stop it: a
    /// Mac may send a hangup to everything in the group of a stopped process, and that would be the test too.
    pub fn start(&mut self) {
        let mut node = self.program(bark());
        node.arg("node")
            .process_group(0)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        self.node = Some(node.spawn().unwrap());
        poll_until("the node answers", || self.ask(&Request::Version).is_some());
    }

    pub fn path(&self, name: &str) -> PathBuf {
        self.root.path().join(name)
    }

    /// A program that finds this place, and nothing of the user who runs the tests: no other node, and no
    /// variable of an agent.
    pub fn program(&self, program: &Path) -> Command {
        let mut command = Command::new(program);
        command
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", self.path("home"))
            .env("BARK_CONFIG_DIR", &self.folders.config)
            .env("BARK_DATA_DIR", &self.folders.data)
            .env("BARK_RUNTIME_DIR", &self.folders.runtime)
            .env("TMPDIR", self.path("closed"))
            .env("TURSO_TMPDIR", self.path("closed"));
        command
    }

    /// What the node answers, if it does.
    pub fn ask(&self, request: &Request) -> Option<Reply> {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            let mut node = Client::connect(&self.folders).await.ok()?;
            let asked = tokio::time::timeout(LIMIT, node.ask(request)).await;
            asked.expect("the node did not answer").ok()
        })
    }

    /// The window: a server that this test started, in the folder `web`. Antigravity gives it no word about
    /// itself, so it gets its mailbox with its first call.
    pub fn window(&self) -> Server {
        let mut server = Server::start(self.mcp());
        assert_eq!(server.name(), "web");
        server
    }

    pub fn mcp(&self) -> Command {
        let mut command = self.program(bark());
        command.arg("mcp").current_dir(self.path("web"));
        command
    }

    /// Another window, which has another process: a shell started its server.
    pub fn other(&self) -> Server {
        let mut command = self.program(Path::new("sh"));
        command
            .args(["-c", "\"$0\" mcp; exit $?"])
            .arg(bark())
            .current_dir(self.path("api"));
        let mut server = Server::start(command);
        assert_eq!(server.name(), "api");
        server
    }

    /// The hook as Antigravity starts it: through a shell, in which the command that `setup` writes puts the
    /// hook in the place of that shell. So the hook is right below this test, which is the window. With
    /// `between`, that many processes without a mailbox are between them: then this test is not its window.
    pub fn hook(&self, between: usize) -> Command {
        self.below(between, "sh", Path::new(PROGRAM))
    }

    /// `shell` is `sh` or `bash`. They differ in when a shell makes way for its last command by itself, which
    /// the command of the hook does not leave to them.
    pub fn below(&self, between: usize, shell: &str, program: &Path) -> Command {
        let mut script = "exec \"$0\" hook".to_owned();
        for _ in 0..between {
            // It stays: something comes after what it starts.
            let inner = script.replace('\'', r"'\''");
            script = format!("{shell} -c '{inner}' \"$0\"; exit $?");
        }
        let mut command = self.program(Path::new(shell));
        command.args(["-c", &script]).arg(program);
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        command
    }

    /// The hook right below this test, through no shell at all.
    pub fn alone(&self) -> Command {
        let mut command = self.program(Path::new(PROGRAM));
        command
            .arg("hook")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        command
    }

    /// What the hook of this window answers to this.
    pub fn says(&self, input: &str) -> String {
        answered(&given(self.hook(0), input))
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        if let Some(mut node) = self.node.take() {
            let _ = node.kill();
            let _ = node.wait();
        }
    }
}

/// `bark mcp`, as Antigravity talks to it.
pub struct Server {
    pub child: Child,
    input: Option<ChildStdin>,
    lines: Receiver<String>,
    asked: u64,
}

impl Server {
    pub fn start(mut command: Command) -> Self {
        command.stdin(Stdio::piped()).stdout(Stdio::piped());
        let mut child = command.spawn().unwrap();
        let input = child.stdin.take();
        let said = BufReader::new(child.stdout.take().unwrap());
        // On a thread of its own, so that `ask` can give up.
        let (sender, lines) = channel();
        std::thread::spawn(move || {
            for line in said.lines().map_while(Result::ok) {
                if sender.send(line).is_err() {
                    break;
                }
            }
        });
        let mut server = Self {
            child,
            input,
            lines,
            asked: 0,
        };
        let params = json!({
            "protocolVersion": "2025-11-25",
            "capabilities": {},
            "clientInfo": {"name": "antigravity-client", "version": "v1.0.0"},
        });
        server.ask("initialize", &params);
        server.write(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#);
        server
    }

    pub fn write(&mut self, message: &str) {
        writeln!(self.input.as_mut().unwrap(), "{message}").unwrap();
    }

    pub fn ask(&mut self, method: &str, params: &Value) -> Value {
        self.asked += 1;
        let id = self.asked;
        let request = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
        self.write(&request.to_string());
        let line = self.lines.recv_timeout(LIMIT);
        let line = line.expect("`bark mcp` did not answer");
        let reply: Value = serde_json::from_str(&line).unwrap_or_else(|_| panic!("{line:?}"));
        assert_eq!(reply["id"], id, "{reply}");
        reply
    }

    /// What a tool says.
    pub fn call(&mut self, tool: &str, arguments: &Value) -> String {
        self.calls(&json!({"name": tool, "arguments": arguments}))
    }

    /// The same, from this conversation.
    pub fn call_in(&mut self, conversation: &str, tool: &str) -> String {
        let meta = json!({"antigravity.google/root_conversation_id": conversation});
        self.calls(&json!({"name": tool, "arguments": {}, "_meta": meta}))
    }

    fn calls(&mut self, params: &Value) -> String {
        let reply = self.ask("tools/call", params);
        let result = &reply["result"];
        let text = result["content"][0]["text"].as_str();
        let text = text.unwrap_or_else(|| panic!("{reply}"));
        assert!(result["isError"] != true, "{text}");
        text.into()
    }

    /// Its mailbox. It has one from here on.
    pub fn name(&mut self) -> String {
        let text = self.call("who", &json!({}));
        let name = text.lines().next().unwrap().strip_prefix("You are ");
        name.unwrap().trim_end_matches('.').into()
    }

    pub fn send(&mut self, to: &str, text: &str) {
        self.call("send", &json!({"to": to, "text": text}));
    }

    pub fn inbox(&mut self) -> Value {
        let text = self.call("inbox", &json!({}));
        serde_json::from_str(&text).unwrap_or(Value::Null)
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        drop(self.input.take());
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// What Antigravity 1.6.4 writes to the hook before the model call with this number, in a conversation that
/// another one started or not.
pub fn input(number: u64, conversation: &str) -> Value {
    json!({
        "conversationId": conversation,
        "rootConversationId": ROOT,
        "hookEventName": "PreInvocation",
        "invocationNum": number,
        "initialNumSteps": 10,
        "workspacePaths": ["/src/web"],
        "transcriptPath": "/src/web/.gemini/antigravity-cli/transcript.jsonl",
        "artifactDirectoryPath": "/src/web/.gemini/antigravity-cli/artifacts",
        "modelName": "auto",
        "lastUserInput": "Fix the failing unit test",
        "cwd": "/src/web",
    })
}

/// The first model call of a turn that the user started.
pub fn turn() -> String {
    input(0, ROOT).to_string()
}

/// Runs it with this on its input, which is closed then.
pub fn given(mut hook: Command, input: &str) -> Output {
    let mut hook = hook.spawn().unwrap();
    let mut stdin = hook.stdin.take().unwrap();
    // It may have ended without reading.
    let _ = stdin.write_all(input.as_bytes());
    drop(stdin);
    output(hook)
}

/// What it wrote for Antigravity, which takes nothing but one JSON object and breaks the turn of the user over
/// some others. It never fails, and writes nothing else.
#[track_caller]
pub fn answered(ran: &Output) -> String {
    assert!(ran.status.success() && ran.stderr.is_empty(), "{ran:?}");
    let said = String::from_utf8(ran.stdout.clone()).unwrap();
    let answer: Value = serde_json::from_str(&said).unwrap_or_else(|_| panic!("{said:?}"));
    assert!(answer.is_object() && said.ends_with('\n'), "{said:?}");
    assert_eq!(said.lines().count(), 1, "{said:?}");
    said
}

/// The answer that has Antigravity tell this to the model.
pub fn tells(text: &str) -> String {
    let answer = json!({"injectSteps": [{"systemMessage": {"systemMessage": text}}]});
    format!("{answer}\n")
}
