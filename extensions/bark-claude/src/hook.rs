//! What Claude Code runs on its events. Its exit code 2 has a meaning: from a hook in the background
//! it starts a turn, but from the hook of a prompt it rejects what the user wrote.

use std::io::IsTerminal as _;
use std::path::Path;
use std::process::ExitCode;
use std::time::Duration;

use bark_client::{
    Change, Client, ClientError, Folders, MachineName, Reply, Request, Unread, WENT_ON, started_by,
    unexpected,
};
use tokio::time::sleep;

use crate::PATIENCE;

const WAKE: u8 = 2;

/// How many senders it names.
const NAMED: usize = 5;

/// Whether somebody uses this session. `claude -p` would not end before a hook that waits does, and
/// others that nobody has tried may do the same.
fn is_interactive() -> bool {
    std::env::var_os("CLAUDE_CODE_ENTRYPOINT").is_some_and(|entry| entry == "cli")
}

/// In the background. It ends when there is mail for its session.
#[tokio::main(flavor = "current_thread")]
pub async fn wait(program: &Path) -> Result<ExitCode, Box<dyn std::error::Error>> {
    if !is_interactive() {
        return Ok(ExitCode::SUCCESS);
    }
    let folders = Folders::locate(|name| std::env::var_os(name))?;
    let session = session()?;
    let mut pause = Duration::from_secs(1);
    // Nobody else waits for this session, so whatever is wrong with the node, it goes on.
    while started_by(session) {
        let asked = match Client::connect_or_start(&folders, program, PATIENCE).await {
            Ok(mut node) => {
                let conversation = conversation();
                let wait = Request::Wait {
                    session,
                    conversation,
                    says_heard: true,
                };
                let asked = node.ask(&wait).await;
                if let Ok(Reply::Unread(_) | Reply::Test) = asked {
                    // If this fails, another hook hears it again.
                    let _ = node.ask(&Request::Heard).await;
                }
                asked
            }
            Err(error) => Err(error),
        };
        match asked {
            Ok(Reply::Unread(unread)) => {
                let (number, from) = (total(&unread), names(&unread));
                eprintln!("bark: {number} new from {from}. The tool `inbox` lists them.");
                return Ok(ExitCode::from(WAKE));
            }
            Ok(Reply::Test) => {
                eprintln!(
                    "bark: a test. Somebody ran `bark test` on this machine to see whether bark can wake \
                    you, and it can. Tell your user in one sentence. There is nothing else to do."
                );
                return Ok(ExitCode::from(WAKE));
            }
            Ok(Reply::Replaced) => return Ok(ExitCode::SUCCESS),
            // It was stopped or killed after it ran well.
            Err(ClientError::Lost(_)) => pause = Duration::from_secs(1),
            _ => {}
        }
        sleep(pause).await;
        pause = (pause * 2).min(Duration::from_secs(30));
    }
    Err("the session that CLAUDE_PID names did not start this, or has ended".into())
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
        let reply = node.ask(&Request::Unread { session }).await?;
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
                println!(
                    "bark: you are {name} now. The conversation that you go on with had this mailbox before."
                );
            }
            let mut parts = Vec::new();
            if !unread.from.is_empty() {
                parts.push(format!("{} unread from {}", total(&unread), names(&unread)));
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
            if !parts.is_empty() {
                println!("bark: {}. The tool `inbox` lists them.", parts.join(", "));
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

fn total(unread: &Unread) -> usize {
    unread.from.iter().map(|(_, number)| number).sum()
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

/// Said as names of sessions, because an agent may choose one such as `user`. One on another machine
/// is named with the label of that machine.
fn names(unread: &Unread) -> String {
    let one = |(name, number): &(String, usize)| match number {
        1 => name.to_string(),
        _ => format!("{name} ({number})"),
    };
    let shown: Vec<_> = unread.from.iter().take(NAMED).map(one).collect();
    let what = match unread.from.len() {
        1 => "session",
        _ => "sessions",
    };
    let more = match unread.from.len().saturating_sub(NAMED) {
        0 => String::new(),
        more => format!(" and {more} more"),
    };
    format!("{what} {}{more}", shown.join(", "))
}
