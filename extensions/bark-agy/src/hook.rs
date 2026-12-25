//! What Antigravity runs before a model call. It takes one JSON object for an answer and nothing else, so this
//! always writes one, and never fails: at worst the empty one, which changes nothing.

use std::io::{IsTerminal as _, Read as _};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use bark_client::{Client, Folders, Process, Reply, Request, Unread};
use serde::Deserialize;
use serde_json::json;

/// For all of it, also for what Antigravity writes to it. The user waits for the model meanwhile.
const LIMIT: Duration = Duration::from_secs(2);

/// How many processes above the hook may be its window. Antigravity 1.6.4 starts a hook through `sh -c`, which
/// makes the window the second one. Where that shell runs the program in its own place, it is the first.
const ABOVE: usize = 2;

/// The answer that changes nothing.
pub const NOTHING: &str = "{}\n";

/// What Antigravity tells the hook. A number that is 0 is written by 1.6.4, but need not be.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Input {
    hook_event_name: Option<String>,
    #[serde(default)]
    invocation_num: u64,
    conversation_id: Option<String>,
    /// The conversation that the user started, also in one that an agent started for a part of its work.
    /// No documentation names it.
    root_conversation_id: Option<String>,
}

impl Input {
    /// Whether the model is called for the first time after the user wrote something. The hook runs before
    /// every call, also after each tool call of a turn, and in the conversations of other agents.
    fn starts_a_turn(&self) -> bool {
        let is_before_a_call = self
            .hook_event_name
            .as_deref()
            .is_none_or(|event| event == "PreInvocation");
        let is_root = match (&self.conversation_id, &self.root_conversation_id) {
            (Some(conversation), Some(root)) => conversation == root,
            _ => true,
        };
        is_before_a_call && self.invocation_num == 0 && is_root
    }
}

/// What Antigravity gets: the line for the model, if there is something to say. Nothing below can make it
/// anything else, not even a panic.
pub fn answer() -> String {
    // Antigravity reads what a hook writes, so a panic says nothing either.
    std::panic::set_hook(Box::new(|_| {}));
    match std::panic::catch_unwind(said) {
        // Only this shape. Over another one, Antigravity breaks the turn of the user.
        Ok(Some(line)) => {
            let answer = json!({"injectSteps": [{"systemMessage": {"systemMessage": line}}]});
            format!("{answer}\n")
        }
        _ => NOTHING.into(),
    }
}

fn said() -> Option<String> {
    let until = Instant::now() + LIMIT;
    if !input(until)?.starts_a_turn() {
        return None;
    }
    // Only now: most calls are not the first of a turn, and those need nothing more.
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .ok()?;
    // The limit is made inside: it needs the clock of the runtime.
    let line = runtime.block_on(async { tokio::time::timeout_at(until.into(), unread()).await });
    line.ok().flatten()
}

/// What Antigravity wrote to the hook.
fn input(until: Instant) -> Option<Input> {
    if std::io::stdin().is_terminal() {
        return None;
    }
    let (sender, text) = mpsc::channel();
    // On a thread of its own: nothing else could give up on it.
    let reads = move || {
        let mut text = Vec::new();
        let read = std::io::stdin().lock().read_to_end(&mut text);
        let _ = sender.send(read.map(|_| text));
    };
    std::thread::Builder::new().spawn(reads).ok()?;
    let left = until.saturating_duration_since(Instant::now());
    let text = text.recv_timeout(left).ok()?.ok()?;
    serde_json::from_slice(&text).ok()
}

/// The line about the mailbox of the window, from the node.
async fn unread() -> Option<String> {
    let folders = Folders::locate(|name| std::env::var_os(name)).ok()?;
    // It starts no node: without one, no window has a mailbox.
    let mut node = Client::connect(&folders).await.ok()?;
    let Reply::Processes(sessions) = node.ask(&Request::Processes).await.ok()? else {
        return None;
    };
    let window = window(|process| sessions.iter().any(|(_, its)| *its == process))?;
    let unread = Request::Unread {
        session: window.pid,
    };
    let Reply::Unread(unread) = node.ask(&unread).await.ok()? else {
        return None;
    };
    line(&unread)
}

/// The window that this hook belongs to: the nearest process above it that has a mailbox. No more than `ABOVE`
/// are looked at: further up may be the session of another agent, from whose shell this Antigravity was started.
fn window(has_mailbox: impl Fn(Process) -> bool) -> Option<Process> {
    let mut below = i32::try_from(std::process::id()).ok()?;
    for _ in 0..ABOVE {
        let above = Process::parent(below)?;
        if has_mailbox(above) {
            return Some(above);
        }
        below = above.pid;
    }
    None
}

/// In the words of the part for Claude Code, but without the names of the senders: nothing that a message or
/// another machine can set goes to the model here.
fn line(unread: &Unread) -> Option<String> {
    let mut parts = Vec::new();
    let number: usize = unread.from.iter().map(|(_, number)| number).sum();
    if number > 0 {
        parts.push(format!("{number} unread"));
    }
    if unread.notices > 0 {
        parts.push(format!(
            "{} of yours ended without an acknowledgement",
            unread.notices
        ));
    }
    if unread.listed > 0 {
        parts.push(format!("{} listed before, not acknowledged", unread.listed));
    }
    (!parts.is_empty()).then(|| format!("bark: {}. The tool `inbox` lists them.", parts.join(", ")))
}
