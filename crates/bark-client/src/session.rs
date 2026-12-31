//! One session of an agent program whose service has many: `bark-<agent> session`. A plugin of bark's in there starts it
//! for the session and speaks with it in lines, one JSON object in each. It starts bark's server below itself, so for the
//! node this process is the session: it has the mailbox, waits for mail while the plugin says so, and all of it ends when
//! the plugin closes its input.
//!
//! It knows no agent program by name. What the lines are is in `docs/extensions.md`.

use std::error::Error;
use std::future::pending;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

use serde_json::{Map, Value, json};
use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader, Lines};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};
use tokio::task::{JoinHandle, JoinSet};
use tokio::time::{sleep_until, timeout};

use crate::unread;
use crate::waiter::{self, TAKEN, words};
use crate::{NOT_YET, Process, Tries, Try, WAKE_OFF};

/// Of the lines. It is the first word of both sides, and who reads another one does nothing.
pub const VERSION: u32 = 1;
/// The version of MCP that it asks for. bark's server may choose another, and nothing here depends on that.
const MCP: &str = "2025-11-25";
const ENDED: &str = "bark's server has ended";
/// The id of the first request. Those of the calls are numbers.
const START: &str = "start";
/// `false` for a session that nothing wakes. bark's server hands it on to the extension that it asks.
const WAKES: &str = "BARK_WAKES";
const CONVERSATION: &str = "BARK_CONVERSATION";
const WINDOW: &str = "BARK_WINDOW";
/// What started this, for bark's server below it. The node may give that the mailbox of the last process of the
/// conversation, which may still be ending.
const SESSION_STARTER: &str = "BARK_SESSION_STARTER";

/// How long what it started may take to end by itself.
const ENDS: Duration = Duration::from_secs(12);
/// How long the node may take to hear that the session has a line, with what the waiter gives it for that.
const HEARS: Duration = Duration::from_secs(75);
// Ended sooner, one whose word comes late would count as one whose word was lost.
const _: () = assert!(HEARS.as_secs() >= waiter::HEARS.as_secs() + 10);
/// The same when all of this ends.
const LAST_WORD: Duration = Duration::from_secs(3);
/// How long what asks at a prompt may take. The plugin lets the prompt go sooner, and says what comes later and is said only once before the next one.
const ASKS: Duration = Duration::from_secs(5);
// Else it would be killed just when it has the answer, and the node says some things only once.
const _: () = assert!(ASKS.as_secs() > unread::ANSWERS.as_secs());
/// Before what waits is started again that ended without a word: at first, and at the most.
const AGAIN: Duration = Duration::from_secs(1);
const AT_MOST: Duration = Duration::from_secs(60);

/// Whether the session for which bark's server asks is one that nothing wakes, whatever its user has set.
pub fn is_never_woken() -> bool {
    std::env::var_os(WAKES).is_some_and(|word| word == "false")
}

/// For a call of `inbox` of which nobody knows whether it was done. bark may have listed the mail, and it announces only what
/// comes after that.
const LIST_AGAIN: &str =
    "Mail may wait for you that nothing announces any more, so call `inbox` again.";

/// What the plugin offers to its agent program, as one line: bark's instructions and tools. No session is here yet, so
/// nobody gets a mailbox for it. `prefix` is what stands before the name of a tool where the agent program shows it to the model,
/// if the plugin has to give it the whole name. A call takes the name without it.
#[tokio::main(flavor = "current_thread")]
pub async fn tools(bark: &Path, prefix: Option<&str>) -> Result<String, Box<dyn Error>> {
    let mut command = Command::new(bark);
    // An empty one: this may run in a session of another agent program, which has one.
    command.env(CONVERSATION, "");
    command.env_remove(WINDOW).env_remove(SESSION_STARTER);
    let mut server = Server::start(command, "bark").await?;
    let instructions = loop {
        if let Said::Started(instructions) = server.next().await? {
            break instructions;
        }
    };
    let list = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"});
    server.write(&list).await?;
    let listed = loop {
        if let Said::Result(_, listed) = server.next().await? {
            break listed;
        }
    };
    let tools = listed["tools"].as_array().ok_or("bark lists no tools")?;
    let tool = |it: &Value| {
        let mut tool = json!({"name": it["name"], "description": it["description"], "input": it["inputSchema"]});
        let name = it["name"].as_str().unwrap_or_default();
        if let Some(prefix) = prefix {
            tool["full_name"] = format!("{prefix}{name}").into();
        }
        if name == "inbox" {
            tool["if_unsure"] = LIST_AGAIN.into();
        }
        tool
    };
    let tools: Vec<_> = tools.iter().map(tool).collect();
    server.ends().await;
    Ok(json!({"version": VERSION, "instructions": instructions, "tools": tools}).to_string())
}

/// `client` is what bark's server hears as the name of the agent program.
pub fn session(bark: &Path, client: &str) -> Result<(), Box<dyn Error>> {
    session_with(bark, client, &std::env::current_exe()?, NOT_YET)
}

/// The same with this program in the place of `bark-<agent>`, which is started to wait for mail, and with this time between two
/// lines about the same mail. For a test, which has no minute.
#[tokio::main(flavor = "current_thread")]
pub async fn session_with(
    bark: &Path,
    client: &str,
    waits: &Path,
    minute: Duration,
) -> Result<(), Box<dyn Error>> {
    // First of all, as that may end at any time.
    let starter = Process::this_and_its_starter().map(|[_, starter]| starter);
    let mut plugin = words();
    say(&json!({"version": VERSION}))?;
    let Some(first) = plugin.recv().await else {
        return Ok(());
    };
    let first = object(&first);
    if first.get("version") != Some(&json!(VERSION)) {
        return Ok(());
    }
    let wakes = first.get("wakes") != Some(&json!(false));
    let mut command = Command::new(bark);
    // Without it the mailbox changes hands only once this has ended.
    match starter.and_then(|its| serde_json::to_string(&its).ok()) {
        Some(its) => command.env(SESSION_STARTER, its),
        None => command.env_remove(SESSION_STARTER),
    };
    command.env(WAKES, if wakes { "true" } else { "false" });
    let mut server = Server::start(command, client).await?;
    let mut waker = Waker::new(bark, waits, minute);
    if wakes {
        waker.says_that_it_runs();
    }
    let mut prompts = JoinSet::new();
    let ended = loop {
        tokio::select! {
            line = plugin.recv() => {
                let Some(line) = line else { break Ok(()) };
                let line = object(&line);
                if let Some(prompt) = line.get("prompt").and_then(Value::as_u64) {
                    let asks = program(waits, bark, "unread");
                    prompts.spawn(before(prompt, asks));
                    continue;
                }
                if let Err(error) = hears(&line, &mut server, &mut waker).await {
                    break Err(error);
                }
            }
            line = server.line() => {
                let said = match line {
                    Ok(line) => server.reads(&line).await,
                    Err(error) => Err(error),
                };
                match said {
                    Err(error) => break Err(error),
                    Ok(Said::Result(call, result)) => say(&answer(call, &result))?,
                    Ok(Said::Failed(call, why)) => {
                        say(&json!({"answer": call, "text": why, "failed": true}))?;
                    }
                    Ok(_) => {}
                }
            }
            Some(Ok(answer)) = prompts.join_next() => say(&answer)?,
            news = waker.next() => match news {
                Woken::Mail(number, line) => say(&json!({"mail": number, "line": line}))?,
                Woken::Off => say(&json!({"off": true}))?,
            },
        }
    };
    tokio::join!(waker.ends(), server.ends());
    ended
}

/// `bark-<agent>` for this session, below this process: the node takes the word for a session only from there.
fn program(program: &Path, bark: &Path, does: &str) -> Command {
    let mut command = Command::new(program);
    command.arg("--bark").arg(bark).arg(does);
    command.arg("--session").arg(std::process::id().to_string());
    command.stderr(Stdio::null()).kill_on_drop(true);
    command
}

/// What the session hears before a prompt, as the answer to that. Whatever goes wrong, it hears nothing: its user waits.
async fn before(prompt: u64, mut asks: Command) -> Value {
    let mut answer = json!({"answer": prompt});
    let asked = asks.stdin(Stdio::null()).output();
    if let Ok(Ok(ran)) = timeout(ASKS, asked).await
        && ran.status.success()
    {
        let said = object(&String::from_utf8_lossy(&ran.stdout));
        for key in ["text", "once"] {
            if let Some(text) = said.get(key).filter(|it| it.is_string()) {
                answer[key] = text.clone();
            }
        }
    }
    answer
}

/// A line of the plugin.
async fn hears(
    line: &Map<String, Value>,
    server: &mut Server,
    waker: &mut Waker,
) -> Result<(), Box<dyn Error>> {
    let number = |name: &str| line.get(name).and_then(Value::as_u64);
    if let (Some(call), Some(tool)) = (number("call"), line.get("tool")) {
        let given = line.get("input").cloned().unwrap_or_else(|| json!({}));
        let params = json!({"name": tool, "arguments": given});
        let call = json!({"jsonrpc": "2.0", "id": call, "method": "tools/call", "params": params});
        server.asks(&call).await?;
    } else if let Some(call) = number("cancel") {
        let params = json!({"requestId": call});
        let method = "notifications/cancelled";
        let cancel = json!({"jsonrpc": "2.0", "method": method, "params": params});
        server.asks(&cancel).await?;
    } else if let Some(waits) = line.get("wait").and_then(Value::as_bool) {
        if !waits && line.get("turn") == Some(&json!(true)) {
            waker.begins_anew();
        }
        waker.waits(waits);
    } else if let Some(mail) = number("told") {
        waker.told(mail, line.get("failed") != Some(&json!(true)));
    }
    Ok(())
}

fn say(line: &Value) -> io::Result<()> {
    let mut out = io::stdout();
    writeln!(out, "{line}")?;
    out.flush()
}

/// Nothing for a line that is no object: a later version may say more, and nothing here ends over that.
fn object(line: &str) -> Map<String, Value> {
    serde_json::from_str(line).unwrap_or_default()
}

fn answer(call: u64, result: &Value) -> Value {
    let content = result["content"].as_array();
    let texts = content.into_iter().flatten();
    let texts: Vec<_> = texts.filter_map(|it| it["text"].as_str()).collect();
    let mut answer = json!({"answer": call, "text": texts.join("\n")});
    if result["isError"] == true {
        answer["failed"] = true.into();
    }
    answer
}

/// bark's server, `bark mcp`.
struct Server {
    child: Child,
    input: Option<ChildStdin>,
    lines: Lines<BufReader<ChildStdout>>,
    /// What waits until it has said that it is there. Then `None`.
    early: Option<Vec<Value>>,
}

/// What it says.
enum Said {
    /// It is there, with its instructions.
    Started(String),
    Result(u64, Value),
    Failed(u64, String),
    /// Nothing for here.
    Other,
}

impl Server {
    async fn start(mut command: Command, client: &str) -> Result<Self, Box<dyn Error>> {
        command.arg("mcp").kill_on_drop(true);
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|error| format!("bark does not start: {error}"))?;
        let lines = child.stdout.take().ok_or("bark has no output")?;
        let info = json!({"name": client, "version": crate::VERSION.as_str()});
        let params = json!({"protocolVersion": MCP, "capabilities": {}, "clientInfo": info});
        let hello =
            json!({"jsonrpc": "2.0", "id": START, "method": "initialize", "params": params});
        let mut server = Self {
            input: child.stdin.take(),
            child,
            lines: BufReader::new(lines).lines(),
            early: Some(Vec::new()),
        };
        server.write(&hello).await?;
        Ok(server)
    }

    async fn next(&mut self) -> Result<Said, Box<dyn Error>> {
        let line = self.line().await?;
        self.reads(&line).await
    }

    async fn write(&mut self, line: &Value) -> Result<(), Box<dyn Error>> {
        let input = self.input.as_mut().ok_or(ENDED)?;
        let line = format!("{line}\n");
        input
            .write_all(line.as_bytes())
            .await
            .map_err(|_| ENDED.into())
    }

    /// Once it is there.
    async fn asks(&mut self, line: &Value) -> Result<(), Box<dyn Error>> {
        match &mut self.early {
            Some(early) => early.push(line.clone()),
            None => self.write(line).await?,
        }
        Ok(())
    }

    /// The next line that it says. Something else may come first and this is dropped: then nothing is lost.
    async fn line(&mut self) -> Result<String, Box<dyn Error>> {
        Ok(self.lines.next_line().await?.ok_or(ENDED)?)
    }

    /// What such a line is. This may write, so it must come to its end.
    async fn reads(&mut self, line: &str) -> Result<Said, Box<dyn Error>> {
        let mut line = object(line);
        let id = line.remove("id");
        if line.contains_key("method") {
            // It may ask whether anybody is there. Nothing else that it could ask is known here.
            if let Some(id) = id {
                let is_ping = line.get("method") == Some(&json!("ping"));
                let mut reply = json!({"jsonrpc": "2.0", "id": id});
                match is_ping {
                    true => reply["result"] = json!({}),
                    false => {
                        reply["error"] = json!({"code": -32601, "message": "Method not found"});
                    }
                }
                self.write(&reply).await?;
            }
            return Ok(Said::Other);
        }
        let why = |line: &Map<String, Value>| {
            let why = line.get("error").and_then(|it| it["message"].as_str());
            why.map(str::to_owned)
        };
        let result = line.remove("result");
        if id == Some(json!(START)) {
            let result = result.ok_or_else(|| why(&line).unwrap_or_else(|| ENDED.into()))?;
            let ready = json!({"jsonrpc": "2.0", "method": "notifications/initialized"});
            self.write(&ready).await?;
            for line in self.early.take().unwrap_or_default() {
                self.write(&line).await?;
            }
            let instructions = result["instructions"].as_str().unwrap_or_default();
            return Ok(Said::Started(instructions.into()));
        }
        let Some(call) = id.and_then(|id| id.as_u64()) else {
            return Ok(Said::Other);
        };
        Ok(match result {
            Some(result) => Said::Result(call, result),
            None => Said::Failed(call, why(&line).unwrap_or_else(|| "bark refused".into())),
        })
    }

    async fn ends(mut self) {
        drop(self.input.take());
        let _ = timeout(ENDS, self.child.wait()).await;
    }
}

/// Has a program of its own wait for the mail of the session, `bark-<agent> wait`: the node takes the word for a session
/// only from one below it.
struct Waker {
    program: PathBuf,
    bark: PathBuf,
    /// The plugin says that the session is idle and may be woken.
    is_wanted: bool,
    waits: Option<Waiting>,
    /// Those that are ending, and have nothing to tell the node.
    ending: JoinSet<()>,
    /// The one that is telling the node that the session has the line, and whether the node knows it then. No other one starts
    /// before that has ended: it would get the same mail.
    tells: Option<JoinHandle<bool>>,
    /// For the same mail, over all that wait one after the other, and over each node.
    tries: Tries,
    /// Between two of them.
    minute: Duration,
    /// They were enough. Nothing counts as told by that, as there may be new mail among it. But nothing wakes the session until it
    /// has had a turn that is not bark's, and the node knows so.
    gave_up: bool,
    mails: u64,
    /// When the next one starts, and how long the one after it waits when that ends without a word.
    starts: Instant,
    pause: Duration,
}

struct Waiting {
    child: Child,
    input: Option<ChildStdin>,
    lines: Lines<BufReader<ChildStdout>>,
    /// What it said, while that is held back.
    held: Option<String>,
    /// What the plugin has got of it, and not answered yet.
    mail: Option<u64>,
}

enum Woken {
    Mail(u64, String),
    /// Its user has turned waking off.
    Off,
}

impl Waker {
    fn new(bark: &Path, program: &Path, minute: Duration) -> Self {
        Self {
            program: program.into(),
            bark: bark.into(),
            is_wanted: false,
            waits: None,
            ending: JoinSet::new(),
            tells: None,
            tries: Tries::default(),
            minute,
            gave_up: false,
            mails: 0,
            starts: Instant::now(),
            pause: AGAIN,
        }
    }

    fn start(&self) -> io::Result<Waiting> {
        let mut command = program(&self.program, &self.bark, "wait");
        if let Some(id) = std::env::var_os(CONVERSATION).filter(|id| !id.is_empty()) {
            command.arg("--conversation").arg(id);
        }
        if self.gave_up {
            command.arg("--gave-up");
        }
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;
        let lines = child.stdout.take().ok_or(io::ErrorKind::BrokenPipe)?;
        Ok(Waiting {
            input: child.stdin.take(),
            child,
            lines: BufReader::new(lines).lines(),
            held: None,
            mail: None,
        })
    }

    /// The session may begin with a turn, and then nothing waits for a while. One that finds its input closed tells the
    /// node that it is there, and ends.
    fn says_that_it_runs(&mut self) {
        // Without its program the node hears nothing now, and the first one that waits says it.
        if let Ok(waiting) = self.start() {
            self.lets_go(waiting);
        }
    }

    /// One that ended without a word, or did not even start, as while bark is updated.
    fn pauses(&mut self) {
        self.starts = Instant::now() + self.pause;
        self.pause = (self.pause * 2).min(AT_MOST);
    }

    /// It ends by itself, and may take a while for that.
    fn lets_go(&mut self, waiting: Waiting) {
        let Waiting {
            mut child, input, ..
        } = waiting;
        drop(input);
        self.ending.spawn(async move {
            let _ = timeout(ENDS, child.wait()).await;
        });
    }

    /// The node is to hear that the session has its mail.
    fn tells(&mut self, waiting: Waiting) {
        let Waiting {
            mut child, input, ..
        } = waiting;
        self.tells = Some(tokio::spawn(async move {
            if let Some(mut input) = input {
                let _ = input.write_all(format!("{TAKEN}\n").as_bytes()).await;
                // Open until it has ended: closed, it would say that nobody is there any more.
                let ended = timeout(HEARS, child.wait()).await;
                return matches!(ended, Ok(Ok(code)) if code.success());
            }
            false
        }));
    }

    /// The session has a turn that bark did not start. Nothing may have waited: it can come in the minute after a line that
    /// failed.
    fn begins_anew(&mut self) {
        self.gave_up = false;
        self.tries = Tries::default();
    }

    fn waits(&mut self, is_wanted: bool) {
        if is_wanted && !self.is_wanted {
            self.starts = Instant::now();
            self.pause = AGAIN;
        }
        self.is_wanted = is_wanted;
        // The plugin has taken that line, and does not say so. It may have become a turn, so it counts as one. When it has
        // crossed with the word to stop, that comes first.
        if is_wanted && self.waits.as_ref().is_some_and(|it| it.mail.is_some()) {
            self.tries.unanswered(Instant::now());
        }
        // Without an answer to its line the next one gets that mail again.
        let is_stale = |it: &mut Waiting| !is_wanted || it.mail.is_some();
        if let Some(waiting) = self.waits.take_if(is_stale) {
            self.lets_go(waiting);
        }
    }

    fn told(&mut self, mail: u64, is_taken: bool) {
        let Some(waiting) = self.waits.take_if(|it| it.mail == Some(mail)) else {
            return;
        };
        // Until the node has heard, also when the session has it: else the next one that waits gets the same mail at once.
        self.tries.unanswered(Instant::now());
        match is_taken {
            true => self.tells(waiting),
            false => self.lets_go(waiting),
        }
    }

    /// The next thing for the plugin. Something else may come first and this is dropped: then nothing is lost.
    async fn next(&mut self) -> Woken {
        loop {
            // Whatever has ended meanwhile.
            while self.ending.try_join_next().is_some() {}
            if let Some(tells) = &mut self.tells {
                let has_heard = tells.await.unwrap_or(false);
                self.tells = None;
                if has_heard {
                    self.tries.is_over();
                }
            }
            let Some(waiting) = &mut self.waits else {
                if !self.is_wanted {
                    pending::<()>().await;
                }
                sleep_until(self.starts.into()).await;
                match self.start() {
                    Ok(waiting) => self.waits = Some(waiting),
                    Err(_) => self.pauses(),
                }
                continue;
            };
            if waiting.mail.is_some() {
                pending::<()>().await;
            }
            if waiting.held.is_none() {
                let Ok(Some(line)) = waiting.lines.next_line().await else {
                    let ended = waiting.child.wait().await;
                    let code = ended.ok().and_then(|it| it.code());
                    self.waits = None;
                    if code == Some(WAKE_OFF.into()) {
                        self.is_wanted = false;
                        return Woken::Off;
                    }
                    self.pauses();
                    continue;
                };
                self.pause = AGAIN;
                // The line does not say which message is the newest.
                self.tries.mail(None);
                waiting.held = Some(line);
            }
            match self.tries.next_after(Instant::now(), self.minute) {
                Try::At(then) => {
                    // It may end meanwhile, when its user turns waking off.
                    tokio::select! {
                        () = sleep_until(then.into()) => {}
                        _ = waiting.lines.next_line() => waiting.held = None,
                    }
                }
                Try::Enough => {
                    self.gave_up = true;
                    if let Some(waiting) = self.waits.take() {
                        self.lets_go(waiting);
                    }
                }
                Try::Now | Try::Nothing => {
                    let Some(line) = waiting.held.take() else {
                        continue;
                    };
                    self.mails += 1;
                    waiting.mail = Some(self.mails);
                    // The plugin says anew when it wants to hear of more.
                    self.is_wanted = false;
                    return Woken::Mail(self.mails, line);
                }
            }
        }
    }

    async fn ends(mut self) {
        if let Some(waiting) = self.waits.take() {
            self.lets_go(waiting);
        }
        if let Some(tells) = self.tells.take() {
            let _ = timeout(LAST_WORD, tells).await;
        }
        while self.ending.join_next().await.is_some() {}
    }
}
