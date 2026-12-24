//! `bark restart`: the installed node takes over from the one that runs.

use std::error::Error;
use std::time::{Duration, Instant};

use bark_node::{Client, ClientError, Folders, Process, Reply, Request, VERSION};
use rustix::process::{Pid, Signal, kill_process};
use tokio::time::{sleep, timeout};

use crate::report::{Done, link, print};
use crate::service;
use crate::words::unexpected;

/// A node says goodbye to other machines, for up to a second, and may wait for a slow disk.
const STOPS: Duration = Duration::from_secs(10);

const STARTS: Duration = Duration::from_secs(10);

#[tokio::main(flavor = "current_thread")]
pub async fn restart() -> Done {
    let folders = Folders::locate(|name| std::env::var_os(name))?;
    let before = match Client::connect(&folders).await {
        Ok(client) => Some(
            client
                .node()
                .ok_or("cannot tell which process the node is")?,
        ),
        Err(ClientError::NotRunning) => None,
        Err(error) => return Err(error.into()),
    };
    if let Some(node) = before {
        service::restart(&folders, Instant::now() + STOPS);
        // Unless systemd did it.
        stop(node).await?;
    }
    // A session may start it first. That is as good.
    let program = std::env::current_exe()?;
    let mut node = Client::connect_or_start(&folders, &program, STARTS).await?;
    let version = match timeout(STARTS, node.ask(&Request::Version)).await?? {
        Reply::Version(version) => version,
        other => return Err(unexpected(other).into()),
    };
    if version != *VERSION {
        return Err(format!(
            "the node that started is bark {version}, and this command is bark {}. Another program of bark \
            started it: a session, or the service. `bark service` shows which one the service starts",
            *VERSION
        )
        .into());
    }
    let mut said = match before {
        Some(_) => format!("The node was restarted. It is bark {version} now.\n"),
        None => format!("No node ran. Now one does: bark {version}.\n"),
    };
    if let Reply::Status(status) = timeout(STARTS, node.ask(&Request::Status)).await??
        && let Some(link) = link(&status)
    {
        said.push_str(&link);
        said.push('\n');
    }
    print(&said)
}

/// Asks it to, and waits until it has. It is not killed: what it still writes would be lost.
async fn stop(node: Process) -> Result<(), Box<dyn Error>> {
    let until = Instant::now() + STOPS;
    if node.runs()
        && let Some(pid) = Pid::from_raw(node.pid)
    {
        match kill_process(pid, Signal::TERM) {
            // It has just ended.
            Err(rustix::io::Errno::SRCH) => {}
            asked => asked?,
        }
    }
    while node.runs() {
        if Instant::now() >= until {
            return Err(format!(
                "the node (process {}) was asked to stop, but it has not stopped yet. It may wait for a slow \
                disk. Try again in a moment",
                node.pid
            )
            .into());
        }
        sleep(Duration::from_millis(20)).await;
    }
    Ok(())
}
