//! What Claude Code runs on its events. Its exit code 2 has a meaning: from a hook in the background
//! it starts a turn, but from the hook of a prompt it rejects what the user wrote.

use std::io::IsTerminal as _;
use std::path::Path;
use std::process::ExitCode;
use std::time::Duration;

use bark_client::{
    Change, Client, ClientError, Folders, MachineName, NAMED, Reply, Request, WENT_ON, Waited,
    before_prompt, unexpected, wait_for_news, went_to,
};

use crate::PATIENCE;

const WAKE: u8 = 2;

/// Whether somebody uses this session. `claude -p` would not end before a hook that waits does, and
/// others that nobody has tried may do the same.
fn is_interactive() -> bool {
    std::env::var_os("CLAUDE_CODE_ENTRYPOINT").is_some_and(|entry| entry == "cli")
}

/// Whether no hook waits in this session, although it may go on after an answer, as in an editor. Not of `claude -p`, which
/// ends by itself, nor of one that does not say how it was started.
pub fn never_waits() -> bool {
    let entry = std::env::var_os("CLAUDE_CODE_ENTRYPOINT").unwrap_or_default();
    !is_interactive() && !entry.is_empty() && entry != "sdk-cli"
}

/// In the background. It ends when there is mail for its session.
#[tokio::main(flavor = "current_thread")]
pub async fn wait(program: &Path) -> Result<ExitCode, Box<dyn std::error::Error>> {
    if !is_interactive() {
        return Ok(ExitCode::SUCCESS);
    }
    let folders = Folders::locate(|name| std::env::var_os(name))?;
    let session = session()?;
    match wait_for_news(&folders, program, PATIENCE, session, conversation()).await {
        Waited::Told(told) => {
            let line = told.news.line();
            told.heard().await;
            eprintln!("{line}");
            Ok(ExitCode::from(WAKE))
        }
        Waited::Replaced => Ok(ExitCode::SUCCESS),
        Waited::Orphan => {
            Err("the session that CLAUDE_PID names did not start this, or has ended".into())
        }
    }
}

/// Before a prompt, so it must be quick and must not start anything.
#[tokio::main(flavor = "current_thread")]
pub async fn unread() -> Result<ExitCode, Box<dyn std::error::Error>> {
    let folders = Folders::locate(|name| std::env::var_os(name))?;
    let session = session()?;
    let asked = async {
        let mut node = Client::connect(&folders).await?;
        if let Some(title) = title().await {
            let titled = node.ask(&Request::Titled { session, title }).await?;
            // An older node does not know it.
            if let Reply::Titled(Some(name)) = titled {
                println!("bark: you are {name} now, after the name of your session.");
            }
        }
        let reply = node
            .ask(&Request::Unread {
                session,
                conversation: None,
            })
            .await?;
        Ok((node, reply))
    };
    let Ok(asked) = tokio::time::timeout(Duration::from_secs(2), asked).await else {
        // The computer is busy. The mail is there at the next prompt too.
        return Ok(ExitCode::SUCCESS);
    };
    match asked {
        Ok((mut node, Reply::Unread(unread))) => {
            if unread.went_on {
                println!("{WENT_ON}");
            }
            if let Some(name) = &unread.went_to {
                println!("{}", went_to(name));
            }
            let mut parts = Vec::new();
            if !unread.from.is_empty() {
                parts.push(format!("{} unread from {}", unread.total(), unread.names()));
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
            let (ended, new) = unread
                .pairings
                .iter()
                .partition::<Vec<_>, _>(|(change, _)| *change == Change::Unpaired);
            for (pairings, what) in [(new, "new"), (ended, "ended")] {
                if !pairings.is_empty() {
                    parts.push(labels(&pairings, what));
                }
            }
            if let Some(line) = before_prompt(&parts, unread.listed) {
                println!("{line}");
            }
            if !unread.pairings.is_empty() {
                // If this fails, the next prompt names them again.
                let heard = node.ask(&Request::Heard);
                let _ = tokio::time::timeout(Duration::from_secs(1), heard).await;
            }
            Ok(ExitCode::SUCCESS)
        }
        Err(ClientError::NotRunning) => Ok(ExitCode::SUCCESS),
        Ok((_, other)) => Err(unexpected(other).into()),
        Err(error) => Err(error.into()),
    }
}

/// What somebody called this session, with `/rename` for example. Claude Code writes it to the hook.
async fn title() -> Option<String> {
    #[derive(serde::Deserialize)]
    struct Input {
        session_title: Option<String>,
    }
    if std::io::stdin().is_terminal() {
        return None;
    }
    let (sender, input) = tokio::sync::oneshot::channel();
    // On a thread of its own: nothing else could give up on it.
    std::thread::spawn(move || {
        let _ = sender.send(serde_json::from_reader::<_, Input>(std::io::stdin().lock()));
    });
    let input = tokio::time::timeout(Duration::from_millis(500), input).await;
    input.ok()?.ok()?.ok()?.session_title
}

/// Claude Code tells it to hooks and MCP servers. `claude --resume` goes on with the same one.
fn conversation() -> Option<String> {
    std::env::var("CLAUDE_CODE_SESSION_ID").ok()
}

/// Claude Code tells it to hooks.
fn session() -> Result<i32, String> {
    let session = std::env::var("CLAUDE_PID").ok();
    let session = session.and_then(|pid| pid.parse().ok());
    session.ok_or_else(|| "CLAUDE_PID is not set: this runs only as a hook of Claude Code".into())
}

/// What the user calls those machines.
fn labels(pairings: &[&(Change, MachineName)], what: &str) -> String {
    let number = pairings.len();
    let shown: Vec<_> = pairings
        .iter()
        .take(NAMED)
        .map(|(_, label)| label.as_str())
        .collect();
    let more = match number.saturating_sub(NAMED) {
        0 => String::new(),
        more => format!(" and {more} more"),
    };
    let plural = if number == 1 { "" } else { "s" };
    format!(
        "{number} {what} pairing{plural} ({}{more})",
        shown.join(", ")
    )
}
