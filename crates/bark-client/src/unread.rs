//! Says what waits for a session, before a prompt of its user, as a program of its own: `bark-<agent> unread`. Its user waits for
//! it, so it starts nothing and has a limit.

use std::error::Error;
use std::io::{self, Write as _};
use std::process::ExitCode;
use std::time::Duration;

use tokio::time::timeout;

use crate::{Client, ClientError, Folders, Reply, Request, Unread, unexpected};

/// For the node. What waits is there at the next prompt too.
pub(crate) const ANSWERS: Duration = Duration::from_secs(4);

/// Prints one line, or nothing when nothing waits. `session` is the process of the session, which must have started this one.
/// `line` has to say all that the node says only once: that a session `went_on` or `went_to` another mailbox.
#[tokio::main(flavor = "current_thread")]
pub async fn says_unread(
    session: i32,
    line: fn(&Unread) -> Option<String>,
) -> Result<ExitCode, Box<dyn Error>> {
    let folders = Folders::locate(|name| std::env::var_os(name))?;
    let asked = async {
        let mut node = Client::connect(&folders).await?;
        node.ask(&Request::Unread { session }).await
    };
    let said = match timeout(ANSWERS, asked).await {
        Ok(Ok(Reply::Unread(unread))) => line(&unread),
        // The computer is busy, or the node starts again.
        Err(_) | Ok(Err(ClientError::NotRunning)) => None,
        Ok(Ok(other)) => return Err(unexpected(other).into()),
        Ok(Err(error)) => return Err(error.into()),
    };
    if let Some(said) = said {
        writeln!(io::stdout(), "{said}")?;
    }
    Ok(ExitCode::SUCCESS)
}
