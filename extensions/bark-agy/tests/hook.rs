//! `bark-agy hook`, as Antigravity runs it before a model call. Here this test stands for the window: it starts
//! the MCP server and the hook, against a node in folders of its own.

use std::fs;
use std::io::{BufRead as _, BufReader, Read as _, Write as _};
use std::os::unix::fs::DirBuilderExt as _;
use std::os::unix::net::UnixListener;
use std::os::unix::process::CommandExt as _;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Output, Stdio};
use std::sync::OnceLock;
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use bark_client::{Client, Folders, NOT_KNOWN, Reply, Request, Unread, line};
use bark_testkit::process::{LIMIT, ended_within, output, run, write_program};
use bark_testkit::wait::{poll_until, poll_until_for};
use serde_json::{Value, json};
use tempfile::TempDir;

const PROGRAM: &str = env!("CARGO_BIN_EXE_bark-agy");

/// How long the hook may take when nothing answers it. It runs before a model call, and the user waits.
const PATIENCE: Duration = Duration::from_secs(4);

const NOTHING: &str = "{}\n";

/// The conversation that the user started.
const ROOT: &str = "ec33ebf9-0cba-4100-8142-c61503f6c587";

/// The bark that gives these tests a node and a server. Cargo builds it only with `--workspace`, and otherwise
/// leaves an old one there, or none. It is looked at once.
fn bark() -> &'static Path {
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
struct Place {
    folders: Folders,
    node: Option<Child>,
    root: TempDir,
}

impl Place {
    fn new() -> Self {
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
    fn with_node() -> Self {
        let mut place = Self::new();
        place.start();
        place
    }

    /// In the foreground, as a service would run it. In a process group of its own, because a test may stop it: a
    /// Mac may send a hangup to everything in the group of a stopped process, and that would be the test too.
    fn start(&mut self) {
        let mut node = self.program(bark());
        node.arg("node")
            .process_group(0)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        self.node = Some(node.spawn().unwrap());
        poll_until("the node answers", || self.ask(&Request::Version).is_some());
    }

    fn path(&self, name: &str) -> PathBuf {
        self.root.path().join(name)
    }

    /// A program that finds this place, and nothing of the user who runs the tests: no other node, and no
    /// variable of an agent.
    fn program(&self, program: &Path) -> Command {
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
    fn ask(&self, request: &Request) -> Option<Reply> {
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
    fn window(&self) -> Server {
        let mut command = self.program(bark());
        command.arg("mcp").current_dir(self.path("web"));
        let mut server = Server::start(command);
        assert_eq!(server.name(), "web");
        server
    }

    /// Another window, which has another process: a shell started its server.
    fn other(&self) -> Server {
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
    fn hook(&self, between: usize) -> Command {
        self.below(between, "sh", Path::new(PROGRAM))
    }

    /// `shell` is `sh` or `bash`. They differ in when a shell makes way for its last command by itself, which
    /// the command of the hook does not leave to them.
    fn below(&self, between: usize, shell: &str, program: &Path) -> Command {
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
    fn alone(&self) -> Command {
        let mut command = self.program(Path::new(PROGRAM));
        command
            .arg("hook")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        command
    }

    /// What the hook of this window answers to this.
    fn says(&self, input: &str) -> String {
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
struct Server {
    child: Child,
    input: Option<ChildStdin>,
    lines: Receiver<String>,
    asked: u64,
}

impl Server {
    fn start(mut command: Command) -> Self {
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

    fn write(&mut self, message: &str) {
        writeln!(self.input.as_mut().unwrap(), "{message}").unwrap();
    }

    fn ask(&mut self, method: &str, params: &Value) -> Value {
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
    fn call(&mut self, tool: &str, arguments: &Value) -> String {
        let params = json!({"name": tool, "arguments": arguments});
        let reply = self.ask("tools/call", &params);
        let result = &reply["result"];
        let text = result["content"][0]["text"].as_str();
        let text = text.unwrap_or_else(|| panic!("{reply}"));
        assert!(result["isError"] != true, "{text}");
        text.into()
    }

    /// Its mailbox. It has one from here on.
    fn name(&mut self) -> String {
        let text = self.call("who", &json!({}));
        let name = text.lines().next().unwrap().strip_prefix("You are ");
        name.unwrap().trim_end_matches('.').into()
    }

    fn send(&mut self, to: &str, text: &str) {
        self.call("send", &json!({"to": to, "text": text}));
    }

    fn inbox(&mut self) -> Value {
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
fn input(number: u64, conversation: &str) -> Value {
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
fn turn() -> String {
    input(0, ROOT).to_string()
}

/// Runs it with this on its input, which is closed then.
fn given(mut hook: Command, input: &str) -> Output {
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
fn answered(ran: &Output) -> String {
    assert!(ran.status.success() && ran.stderr.is_empty(), "{ran:?}");
    let said = String::from_utf8(ran.stdout.clone()).unwrap();
    let answer: Value = serde_json::from_str(&said).unwrap_or_else(|_| panic!("{said:?}"));
    assert!(answer.is_object() && said.ends_with('\n'), "{said:?}");
    assert_eq!(said.lines().count(), 1, "{said:?}");
    said
}

/// The answer that has Antigravity tell this to the model.
fn tells(text: &str) -> String {
    let answer = json!({"injectSteps": [{"systemMessage": {"systemMessage": text}}]});
    format!("{answer}\n")
}

fn unread(number: usize) -> String {
    tells(&format!(
        "bark: {number} unread. The tool `inbox` lists them."
    ))
}

#[test]
fn the_processes_between_are_as_many_as_the_tests_say() {
    let place = Place::new();
    let probe = place.path("probe");
    let script = "#!/bin/sh\none=$PPID\ntwo=$(ps -o ppid= -p $one)\nthree=$(ps -o ppid= -p $two)\n\
        echo $one $two $three\n";
    write_program(&probe, script);
    let own = std::process::id().to_string();
    for shell in ["sh", "bash"] {
        for between in 0..3 {
            let ran = given(place.below(between, shell, &probe), "");
            let said = String::from_utf8(ran.stdout).unwrap();
            let above: Vec<_> = said.split_whitespace().collect();
            assert_eq!(above.len(), 3, "{said:?}");
            assert_eq!(above[between], own, "{shell} {between}: {said:?}");
        }
    }
}

#[test]
fn at_the_start_of_a_turn_it_says_how_much_mail_is_unread() {
    let place = Place::with_node();
    let mut web = place.window();
    let mut api = place.other();
    assert_eq!(place.says(&turn()), NOTHING);
    api.send("web", "SECRET one");
    api.send("web", "SECRET two");
    assert_eq!(place.says(&turn()), unread(2));
    // Asking changes nothing.
    assert_eq!(place.says(&turn()), unread(2));
    // Nothing of a message, and not who wrote it: only bark's own words reach the model.
    assert!(!place.says(&turn()).contains("api"));
    assert_eq!(web.inbox()["messages"].as_array().unwrap().len(), 2);
    assert_eq!(api.name(), "api");
}

#[test]
fn it_finds_its_window_whatever_shell_antigravity_starts_it_through() {
    let place = Place::with_node();
    let _web = place.window();
    place.other().send("web", "hello");
    for shell in ["sh", "bash"] {
        let hook = place.below(0, shell, Path::new(PROGRAM));
        assert_eq!(answered(&given(hook, &turn())), unread(1), "{shell}");
    }
    // And through none.
    let hook = place.alone();
    assert_eq!(answered(&given(hook, &turn())), unread(1));
}

#[test]
fn it_does_not_take_a_mailbox_from_further_up() {
    let place = Place::with_node();
    let _web = place.window();
    place.other().send("web", "hello");
    assert_eq!(place.says(&turn()), unread(1));
    // Somebody started an Antigravity from the shell of this window. That one has no mailbox yet, and its
    // hooks must not tell its model about the mail of this window.
    for shell in ["sh", "bash"] {
        for between in 1..3 {
            let hook = place.below(between, shell, Path::new(PROGRAM));
            let said = answered(&given(hook, &turn()));
            assert_eq!(said, NOTHING, "{shell} {between}");
        }
    }
}

#[test]
fn it_says_nothing_when_no_window_above_it_has_a_mailbox() {
    let place = Place::with_node();
    let mut api = place.other();
    assert_eq!(api.name(), "api");
    for between in 0..3 {
        let said = answered(&given(place.hook(between), &turn()));
        assert_eq!(said, NOTHING, "{between}");
    }
}

#[test]
fn it_also_says_what_was_listed_and_not_acknowledged() {
    let place = Place::with_node();
    let mut web = place.window();
    let mut api = place.other();
    api.send("web", "one");
    api.send("web", "two");
    let listed = web.inbox();
    let expected = "bark: 2 listed before, not acknowledged. If you do not know them, the tool `inbox` \
        lists them again.";
    assert_eq!(place.says(&turn()), tells(expected));
    api.send("web", "three");
    let expected =
        "bark: 1 unread, 2 listed before, not acknowledged. The tool `inbox` lists them.";
    assert_eq!(place.says(&turn()), tells(expected));
    let last = web.inbox()["messages"][2]["id"].clone();
    let ids = json!([
        listed["messages"][0]["id"],
        listed["messages"][1]["id"],
        last
    ]);
    web.call("ack", &json!({"ids": ids}));
    assert_eq!(place.says(&turn()), NOTHING);
}

/// They may have been read, so it must not say that they were not delivered.
#[test]
fn it_also_says_what_ended_without_an_acknowledgement() {
    let mut place = Place::new();
    fs::write(
        place.folders.config.join("config.toml"),
        "message_ttl = \"1s\"\n",
    )
    .unwrap();
    place.start();
    let mut web = place.window();
    let mut api = place.other();
    web.send("api", "hello");
    // The first makes the node look at the mailbox, and the second tell the sender.
    let mut looks = || {
        api.inbox();
        let id = "00000000-0000-4000-8000-000000000000";
        api.ask(
            "tools/call",
            &json!({"name": "ack", "arguments": {"ids": [id]}}),
        );
    };
    // This test is the window, so the node would not tell it what the hook is told. Its log says when.
    let log = Request::Log {
        id: None,
        at_most: 10,
    };
    poll_until_for("the message has expired", LIMIT, || {
        looks();
        let log = place.ask(&log).map(|log| line(&log));
        log.is_some_and(|log| String::from_utf8_lossy(&log).contains("\"expired\""))
    });
    looks();
    let expected =
        "bark: 1 of yours ended without an acknowledgement. The tool `inbox` lists them.";
    assert_eq!(place.says(&turn()), tells(expected));
}

#[test]
fn it_says_it_only_before_the_first_model_call_of_a_turn_that_the_user_started() {
    let place = Place::new();
    let _node = mail(&place);
    assert_eq!(place.says(&input(0, ROOT).to_string()), unread(1));
    // After each tool call of the turn it runs again.
    for number in [1, 2, 11] {
        assert_eq!(place.says(&input(number, ROOT).to_string()), NOTHING);
    }
    // In a conversation that an agent started for a part of its work.
    let part = "7d1a2f66-3f0e-4c57-9b1c-0c1d2e3f4a5b";
    assert_eq!(place.says(&input(0, part).to_string()), NOTHING);
    // On another event, the answer would have another shape.
    for event in ["SessionStart", "Stop", "PreToolUse", ""] {
        let mut other = input(0, ROOT);
        other["hookEventName"] = event.into();
        assert_eq!(place.says(&other.to_string()), NOTHING, "{event}");
    }
}

#[test]
fn it_takes_an_input_without_the_fields_that_antigravity_may_leave_out() {
    let place = Place::new();
    let _node = mail(&place);
    // A number that is 0 is often not written, and one field is in no documentation.
    for missing in ["invocationNum", "rootConversationId", "hookEventName"] {
        let mut input = input(0, ROOT);
        input.as_object_mut().unwrap().shift_remove(missing);
        assert_eq!(place.says(&input.to_string()), unread(1), "{missing}");
    }
    // And one with more than it knows.
    let mut more = input(0, ROOT);
    more["somethingNew"] = json!({"a": [1, 2]});
    assert_eq!(place.says(&more.to_string()), unread(1));
}

#[test]
fn whatever_it_is_given_it_answers_what_antigravity_can_read() {
    let place = Place::new();
    let _node = mail(&place);
    let inputs = [
        "",
        "\n",
        "not JSON",
        "{",
        "[]",
        "5",
        "null",
        "{\"invocationNum\": \"0\"}",
        "{\"invocationNum\": -1}",
        "{\"invocationNum\": 0, \"conversationId\": 5}",
        "{\"hookEventName\": 5}",
        "\u{1b}[31m",
    ];
    for input in inputs {
        assert_eq!(place.says(input), NOTHING, "{input:?}");
    }
    let long = format!("{{\"lastUserInput\": \"{}\"}}", "a".repeat(1 << 20));
    assert_eq!(place.says(&long), unread(1));
}

#[test]
fn whatever_else_is_on_its_line_it_answers_what_antigravity_can_read() {
    let place = Place::new();
    let _node = mail(&place);
    for more in [&["--anything"][..], &["more"], &["--bark"], &["hook"]] {
        let mut hook = place.alone();
        hook.args(more);
        assert_eq!(answered(&given(hook, &turn())), NOTHING, "{more:?}");
    }
}

#[test]
fn it_answers_also_when_it_can_open_nothing() {
    let place = Place::new();
    let _node = mail(&place);
    let mut hook = place.program(Path::new("sh"));
    // Its input, its two outputs, and one more. That one is needed to load it, so nothing that this test got from
    // whoever started it may lie there.
    hook.args(["-c", "exec 3<&-; ulimit -n 4; exec \"$0\" hook", PROGRAM]);
    hook.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    assert_eq!(answered(&given(hook, &turn())), NOTHING);
}

#[test]
fn a_call_that_is_not_the_first_of_a_turn_does_not_reach_for_the_node() {
    let place = Place::new();
    place.folders.prepare().unwrap();
    let node = UnixListener::bind(place.folders.socket()).unwrap();
    assert_eq!(place.says(&input(1, ROOT).to_string()), NOTHING);
    assert_eq!(place.says("not JSON"), NOTHING);
    node.set_nonblocking(true).unwrap();
    let came = node.accept().map(|_| ());
    assert_eq!(
        came.map_err(|error| error.kind()),
        Err(std::io::ErrorKind::WouldBlock)
    );
}

#[test]
fn it_does_not_wait_for_an_input_that_never_ends() {
    let place = Place::new();
    let _node = mail(&place);
    let mut hook = place.hook(0).spawn().unwrap();
    // Not closed while it runs.
    let stdin = hook.stdin.take().unwrap();
    assert!(ended_within(&mut hook, PATIENCE).success());
    drop(stdin);
    assert_eq!(answered(&output(hook)), NOTHING);
}

#[test]
fn without_a_node_it_says_nothing_and_starts_none() {
    let place = Place::new();
    for between in 0..2 {
        let said = answered(&given(place.hook(between), &turn()));
        assert_eq!(said, NOTHING);
    }
    assert!(!place.folders.runtime.exists());
    assert!(!place.folders.data.exists());
}

#[test]
fn a_node_that_does_not_answer_costs_the_user_a_moment_and_no_more() {
    let place = Place::with_node();
    let _web = place.window();
    place.other().send("web", "hello");
    assert_eq!(place.says(&turn()), unread(1));
    let node = place.node.as_ref().unwrap().id().to_string();
    let signal = |name: &str| {
        let sent = run(Command::new("kill").args([name, &node]));
        assert!(sent.status.success(), "{sent:?}");
    };
    signal("-STOP");
    let started = Instant::now();
    let said = answered(&given(place.hook(0), &turn()));
    let took = started.elapsed();
    signal("-CONT");
    assert_eq!(said, NOTHING);
    assert!(took < PATIENCE, "{took:?}");
    poll_until("the node answers again", || {
        place.says(&turn()) == unread(1)
    });
}

/// Something that stands for a node, and answers each request on a connection with the next of these lines.
/// It serves one hook after the other, and gives back what each asked.
fn stand_in(place: &Place, replies: Vec<Vec<u8>>) -> Receiver<Vec<String>> {
    place.folders.prepare().unwrap();
    let listener = UnixListener::bind(place.folders.socket()).unwrap();
    let (sender, asked) = channel();
    std::thread::spawn(move || {
        for stream in listener.incoming().map_while(Result::ok) {
            let mut requests = Vec::new();
            let mut lines = BufReader::new(&stream).lines();
            let mut replies = replies.iter();
            while let Some(Ok(request)) = lines.next() {
                requests.push(request);
                match replies.next() {
                    Some(reply) => (&stream).write_all(reply).unwrap(),
                    // It says no more, and keeps the connection.
                    None => {
                        let _ = (&stream).read(&mut [0; 1]);
                    }
                }
            }
            if sender.send(requests).is_err() {
                break;
            }
        }
    });
    asked
}

fn text(request: &Request) -> String {
    String::from_utf8(line(request)).unwrap().trim().into()
}

/// What the hook asks when this test is its window.
fn window() -> Request {
    let session = i32::try_from(std::process::id()).unwrap();
    Request::Unread { session }
}

/// A stand-in for a node in which this test is a window with one unread message. For the tests that are about
/// what the hook is given, and not about the node.
fn mail(place: &Place) -> Receiver<Vec<String>> {
    let reply = Reply::Unread(Unread {
        from: vec![("api".into(), 1)],
        ..Unread::default()
    });
    stand_in(place, vec![line(&reply)])
}

#[test]
fn it_asks_for_the_mailbox_of_the_window_and_for_no_other() {
    let place = Place::new();
    let reply = Reply::Unread(Unread {
        from: vec![("api".into(), 2), ("web@laptop".into(), 1)],
        ..Unread::default()
    });
    let asked = stand_in(&place, vec![line(&reply)]);
    assert_eq!(place.says(&turn()), unread(3));
    // One question, about the process right above it: the node knows whether that one has a mailbox.
    let asked = asked.recv_timeout(LIMIT).unwrap();
    assert_eq!(asked, [text(&window())]);
}

#[test]
fn it_says_each_kind_from_the_first_one_on() {
    let place = Place::new();
    let reply = Reply::Unread(Unread {
        notices: 1,
        listed: 1,
        ..Unread::default()
    });
    let _node = stand_in(&place, vec![line(&reply)]);
    let expected = "bark: 1 of yours ended without an acknowledgement, 1 listed before, not acknowledged. The \
        tool `inbox` lists them.";
    assert_eq!(place.says(&turn()), tells(expected));
}

/// The node says it once, so nobody else would tell the agent.
#[test]
fn it_says_the_new_name_of_the_session() {
    let named =
        "bark: you are web-2 now. The conversation that you go on with had this mailbox before.";
    for (number, expected) in [
        (0, named.to_owned()),
        (
            1,
            format!("{named}\nbark: 1 unread. The tool `inbox` lists them."),
        ),
    ] {
        let place = Place::new();
        let from = (number > 0).then(|| ("api".into(), number));
        let reply = Reply::Unread(Unread {
            from: from.into_iter().collect(),
            went_to: Some("web-2".parse().unwrap()),
            ..Unread::default()
        });
        let _node = stand_in(&place, vec![line(&reply)]);
        assert_eq!(place.says(&turn()), tells(&expected));
    }
}

/// Their sum is more than a number holds, and adding them up stops the program where it checks that.
#[test]
fn a_node_whose_numbers_break_it_gets_the_answer_that_changes_nothing() {
    let place = Place::new();
    let reply = Reply::Unread(Unread {
        from: vec![("api".into(), usize::MAX), ("web@laptop".into(), 1)],
        ..Unread::default()
    });
    let _node = stand_in(&place, vec![line(&reply)]);
    assert_eq!(place.says(&turn()), NOTHING);
}

#[test]
fn an_older_node_that_does_not_know_the_question_gets_no_other() {
    let place = Place::new();
    let refused = line(&Reply::Failed(format!("{NOT_KNOWN}: unknown variant")));
    let asked = stand_in(&place, vec![refused]);
    assert_eq!(place.says(&turn()), NOTHING);
    assert_eq!(asked.recv_timeout(LIMIT).unwrap(), [text(&window())]);
}

#[test]
fn an_answer_that_it_cannot_read_is_no_news() {
    for reply in [
        b"not JSON\n".to_vec(),
        b"{\"unread\": 5}\n".to_vec(),
        line(&Reply::Failed("no".into())),
        line(&Reply::Noted),
        line(&Reply::Processes(Vec::new())),
    ] {
        let place = Place::new();
        let _asked = stand_in(&place, vec![reply.clone()]);
        assert_eq!(place.says(&turn()), NOTHING, "{reply:?}");
    }
}

#[test]
fn a_node_that_never_answers_costs_the_user_a_moment_and_no_more() {
    let place = Place::new();
    let _asked = stand_in(&place, Vec::new());
    let mut hook = place.hook(0).spawn().unwrap();
    hook.stdin
        .take()
        .unwrap()
        .write_all(turn().as_bytes())
        .unwrap();
    assert!(ended_within(&mut hook, PATIENCE).success());
    assert_eq!(answered(&output(hook)), NOTHING);
}
