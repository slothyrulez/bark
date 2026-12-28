//! Says what waits for a session, before a prompt of its user, as a program of its own: `bark-<agent> unread`. Its user waits for
//! it, so it starts nothing and has a limit.

use std::error::Error;
use std::io::{self, Write as _};
use std::process::ExitCode;
use std::time::Duration;

use serde_json::json;
use tokio::time::timeout;

use crate::{Client, ClientError, Folders, Reply, Request, Unread, unexpected};

/// For the node. What waits is there at the next prompt too.
pub(crate) const ANSWERS: Duration = Duration::from_secs(4);

/// Prints a line of JSON, or nothing when nothing waits: `text` is what `line` makes of it, and `once` the same of what the node says
/// only once, if that is in it. `session` is the process of the session, which must have started this one. If that
/// process may have several sessions, `conversation` says which one it is about.
#[tokio::main(flavor = "current_thread")]
pub async fn says_unread(
    session: i32,
    conversation: Option<String>,
    line: fn(&Unread) -> Option<String>,
) -> Result<ExitCode, Box<dyn Error>> {
    let folders = Folders::locate(|name| std::env::var_os(name))?;
    let asked = async {
        let mut node = Client::connect(&folders).await?;
        node.ask(&Request::Unread {
            session,
            conversation,
        })
        .await
    };
    let unread = match timeout(ANSWERS, asked).await {
        Ok(Ok(Reply::Unread(unread))) => unread,
        // The computer is busy, or the node starts again.
        Err(_) | Ok(Err(ClientError::NotRunning)) => return Ok(ExitCode::SUCCESS),
        Ok(Ok(other)) => return Err(unexpected(other).into()),
        Ok(Err(error)) => return Err(error.into()),
    };
    if let Some(text) = line(&unread) {
        let mut said = json!({"text": text});
        if let Some(once) = line(&unread.only_once()) {
            said["once"] = once.into();
        }
        writeln!(io::stdout(), "{said}")?;
    }
    Ok(ExitCode::SUCCESS)
}
