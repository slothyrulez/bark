//! What the user called a session in Claude Code, with `--name` or `/rename`. bark names its mailbox after that.

use std::io::IsTerminal as _;
use std::time::Duration;

use bark_client::{Client, Folders, Reply, Request};

use crate::PATIENCE;

/// What Claude Code writes to a hook.
#[derive(serde::Deserialize)]
pub struct Input {
    hook_event_name: Option<String>,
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

/// Passes on the title that the session starts with, while its hook waits: others can write to it by that name before
/// anybody has prompted it. At a prompt the hook that runs before it does that, and can say so to the session.
pub async fn passes_on(folders: &Folders, session: i32) {
    let input = input().await;
    let input = input.filter(|it| it.hook_event_name.as_deref() == Some("SessionStart"));
    let Some(title) = input.and_then(|it| it.session_title) else {
        return;
    };
    let mut pause = Duration::from_millis(250);
    // Its server may not have its mailbox yet, or the node is not there or an older one.
    while !is_taken(folders, session, &title).await {
        tokio::time::sleep(pause).await;
        pause = (pause * 2).min(Duration::from_secs(30));
    }
}

/// Whether the node has it now. It starts none: the hook does that, which waits for mail.
async fn is_taken(folders: &Folders, session: i32, title: &str) -> bool {
    let called = Request::Called {
        session,
        title: title.into(),
    };
    let asked = async { Client::connect(folders).await?.ask(&called).await };
    let asked = tokio::time::timeout(PATIENCE, asked).await;
    matches!(asked, Ok(Ok(Reply::Noted)))
}
