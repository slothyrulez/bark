//! What the user called a session in Claude Code, with `--name` or `/rename`. bark names its mailbox after that.

use std::convert::Infallible;
use std::io::IsTerminal as _;
use std::path::Path;
use std::time::Duration;

use bark_client::{Client, Folders, Reply, Request, read_file};
use tokio::time::sleep;

use crate::PATIENCE;
use crate::setup::claude_folder;

/// How often it looks at the title.
const LOOKS: Duration = Duration::from_secs(2);
/// When it asks a node again that has not taken the title.
const SOON: Duration = Duration::from_millis(250);
/// More than the file of a session has.
const LONGEST: u64 = 64 * 1024;

/// What Claude Code writes to a hook.
#[derive(serde::Deserialize)]
pub struct Input {
    /// Only what somebody chose. A title that Claude Code made up is not in it.
    pub session_title: Option<String>,
}

pub async fn input() -> Option<Input> {
    if std::io::stdin().is_terminal() {
        return None;
    }
    let (sender, input) = tokio::sync::oneshot::channel();
    // On a thread of its own: nothing else could give up on it.
    std::thread::spawn(move || {
        let _ = sender.send(serde_json::from_reader::<_, Input>(std::io::stdin().lock()));
    });
    let input = tokio::time::timeout(Duration::from_millis(500), input).await;
    input.ok()?.ok()?.ok()
}

/// Passes on what the session is called, for as long as its hook waits: others can write to it by that name before anybody
/// has prompted it. The hook that runs before a prompt does the same, and can say so to the session.
pub async fn passes_on(folders: &Folders, session: i32, conversation: &str) -> Infallible {
    let file = claude_folder().map(|it| it.join(format!("sessions/{session}.json")));
    // With `--name`, or because somebody goes on with a session that has a title: Claude Code says so to the first hook. At a
    // prompt it is the title that the other hook passes on too, and whichever comes first, that one says it.
    let mut title = input().await.and_then(|it| it.session_title);
    let mut taken = None;
    let mut again = SOON;
    loop {
        let is_open = match &title {
            Some(now) if title != taken => !is_taken(folders, session, conversation, now).await,
            _ => false,
        };
        if is_open {
            // Its server may not have its mailbox yet, or that of another conversation, or the node is not there or an older one.
            sleep(again).await;
            again = (again * 2).min(Duration::from_secs(30));
        } else {
            taken.clone_from(&title);
            again = SOON;
            sleep(LOOKS).await;
        }
        let now = file.as_deref();
        let now = now.and_then(|file| named(file, session, conversation));
        title = now.or(title);
    }
}

/// The title in the file that Claude Code keeps of each session that runs. After a `/rename` nothing else says it before the
/// next prompt. The file is described nowhere, so whatever does not look as expected means that nothing is known. bark reads
/// these files too, in `background.rs`, for a session that moves to the background.
fn named(file: &Path, session: i32, conversation: &str) -> Option<String> {
    #[derive(serde::Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Session {
        pid: i32,
        session_id: String,
        name: String,
        name_source: String,
    }
    let text = read_file(file, LONGEST).ok()??;
    let its: Session = serde_json::from_slice(&text).ok()?;
    // The file of a process from before may still be there, or of the conversation from before a `/clear`.
    let is_its = its.pid == session && its.session_id == conversation;
    // Not one that Claude Code made up, `auto` or `derived`: the hook before a prompt does not get those either.
    let is_chosen = ["user", "peer"].contains(&its.name_source.as_str());
    (is_its && is_chosen).then_some(its.name)
}

/// Whether the node has it now. It starts none: the hook does that, which waits for mail.
async fn is_taken(folders: &Folders, session: i32, conversation: &str, title: &str) -> bool {
    let called = Request::Called {
        session,
        conversation: conversation.into(),
        title: title.into(),
    };
    let asked = async { Client::connect(folders).await?.ask(&called).await };
    let asked = tokio::time::timeout(PATIENCE, asked).await;
    matches!(asked, Ok(Ok(Reply::Noted)))
}
