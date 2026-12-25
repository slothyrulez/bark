//! What Antigravity runs before a model call. It takes one JSON object for an answer and nothing else, so this
//! always writes one, and never fails: at worst the empty one, which changes nothing.

use std::io::IsTerminal as _;
use std::time::Duration;

use bark_client::{Client, Folders, Process, Reply, Request, Unread};
use serde::Deserialize;
use serde_json::json;

/// For all of it, also for what Antigravity writes to it. The user waits for the model meanwhile.
const LIMIT: Duration = Duration::from_secs(2);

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

/// What Antigravity gets: the line for the model, if there is something to say.
#[tokio::main(flavor = "current_thread")]
pub async fn answer() -> String {
    let said = tokio::time::timeout(LIMIT, said()).await;
    let answer = match said.ok().flatten() {
        // Only this shape. Over another one, Antigravity breaks the turn of the user.
        Some(line) => json!({"injectSteps": [{"systemMessage": {"systemMessage": line}}]}),
        None => json!({}),
    };
    format!("{answer}\n")
}

async fn said() -> Option<String> {
    if !input().await?.starts_a_turn() {
        return None;
    }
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

async fn input() -> Option<Input> {
    if std::io::stdin().is_terminal() {
        return None;
    }
    let (sender, input) = tokio::sync::oneshot::channel();
    // On a thread of its own: nothing else could give up on it.
    std::thread::spawn(move || {
        let _ = sender.send(serde_json::from_reader::<_, Input>(std::io::stdin().lock()));
    });
    input.await.ok()?.ok()
}

/// The window that this hook belongs to: the nearest process above it that has a mailbox. Antigravity starts
/// the hook through a shell, so the window is two above. Only those two are looked at: further up may be the
/// session of another agent, from whose shell this Antigravity was started.
fn window(has_mailbox: impl Fn(Process) -> bool) -> Option<Process> {
    let own = i32::try_from(std::process::id()).ok()?;
    let parent = Process::parent(own)?;
    if has_mailbox(parent) {
        return Some(parent);
    }
    Process::parent(parent.pid).filter(|above| has_mailbox(*above))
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
