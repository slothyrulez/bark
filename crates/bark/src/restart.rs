//! `bark restart`: the installed node takes over from the one that runs.

use std::error::Error;
use std::path::Path;
use std::time::{Duration, Instant};

use bark_node::{
    Client, ClientError, Config, Folders, NOT_KNOWN, Process, Reply, Request, VERSION, is_in_use,
    link_secret, shown, signing_key, store_key, unexpected,
};
use rustix::process::{Pid, Signal, kill_process};
use tokio::time::{sleep, timeout};

use crate::report::{Done, link, print};
use crate::service;

/// A node says goodbye to other machines, for up to a second, and may wait for a slow disk.
const STOPS: Duration = Duration::from_secs(10);

const STARTS: Duration = Duration::from_secs(10);

/// For a question that is not worth more. A node that hangs should be restarted too.
const ANSWERS: Duration = Duration::from_secs(2);

#[tokio::main(flavor = "current_thread")]
pub async fn restart() -> Done {
    let folders = Folders::locate(|name| std::env::var_os(name))?;
    let before = match Client::connect(&folders).await {
        Ok(client) => {
            let node = client.node();
            let node = node.ok_or("cannot tell which process the node is, so nothing changed")?;
            let by_systemd = service::has_node(&folders).map_err(|why| {
                format!(
                    "systemd does not say whether it runs the node, so nothing changed: {why}. Try again, or \
                    stop the node with `kill {}`: the next session starts another, unless only systemd has \
                    its keys",
                    node.pid
                )
            })?;
            fits(&folders, client, by_systemd).await?;
            Some((node, by_systemd))
        }
        Err(ClientError::NotRunning) => None,
        Err(error) => return Err(error.into()),
    };
    service::forgive(&folders);
    if let Some((node, by_systemd)) = before {
        // Only systemd may have the keys for the next one, so it is not stopped without it.
        if by_systemd
            && let Err(why) = service::restart(STOPS)
            && node.runs()
        {
            return Err(format!(
                "systemd has not restarted the node: {why}. It may still wait for the old one to stop. \
                `bark status` shows which one runs"
            )
            .into());
        }
        // Unless systemd did it.
        stop(node).await?;
    }
    // A session may start it first. That is as good.
    let program = std::env::current_exe()?;
    let mut node = Client::connect_or_start(&folders, &program, STARTS).await?;
    let late = "the new node runs, but it does not answer yet. `bark status` shows when it does";
    let version = timeout(STARTS, node.ask(&Request::Version)).await;
    let version = match version.map_err(|_| late)?? {
        Reply::Version(version) => format!("bark {version}"),
        Reply::Failed(why) if why.starts_with(NOT_KNOWN) => "an older bark".into(),
        other => return Err(unexpected(other).into()),
    };
    if version != format!("bark {}", *VERSION) {
        return Err(format!(
            "the node that started is {version}, and this command is bark {}. Another program of bark \
            started it: a session, or the service. `bark service` shows which one the service starts",
            *VERSION
        )
        .into());
    }
    let mut said = match before {
        Some(_) => format!("The node was restarted. It is {version} now.\n"),
        None => format!("No node ran. Now one does: {version}.\n"),
    };
    said.extend(service::misses_node(&folders));
    let status = timeout(STARTS, node.ask(&Request::Status)).await;
    if let Reply::Status(status) = status.map_err(|_| late)??
        && let Some(link) = link(&status)
    {
        said.push_str(&link);
        said.push('\n');
    }
    print(&said)
}

/// Whether a node for these folders can take over from the one that runs. Otherwise the sessions would come
/// back to an empty mailbox, or to no node.
async fn fits(folders: &Folders, mut node: Client, by_systemd: bool) -> Result<(), Box<dyn Error>> {
    let others = || {
        format!(
            "the node that runs is for other folders than {} and {}, so nothing changed. Run this with the \
            BARK_* settings that it was started with",
            shown::path(&folders.data),
            shown::path(&folders.config)
        )
    };
    if !is_in_use(folders) || !folders.config.is_dir() {
        return Err(others().into());
    }
    // Without its answer, what else is looked at has to be enough.
    let status = match timeout(ANSWERS, node.ask(&Request::Status)).await {
        Ok(Ok(Reply::Status(status))) => Some(status),
        _ => None,
    };
    // The lock may be that of a third node. One in the background says where its log is.
    let log = status
        .as_ref()
        .and_then(|it| it.log.as_ref()?.as_ref().ok());
    if log.is_some_and(|log| !is_same(Path::new(log), &folders.log())) {
        return Err(others().into());
    }
    let unchanged = |why: &dyn Error| format!("{why}, so nothing changed");
    folders.prepare().map_err(|why| unchanged(&why))?;
    let config = Config::load(&folders.config.join("config.toml"));
    let config = config.map_err(|why| unchanged(&why))?;
    // The unit names its folders, and systemd may give it keys that are in none of them.
    if by_systemd {
        return Ok(());
    }
    store_key(folders, None).map_err(|why| unchanged(&why))?;
    let own = signing_key(folders, None).map_err(|why| unchanged(&why))?;
    let Some(status) = status else { return Ok(()) };
    if status.machine != own.machine_key() {
        return Err(others().into());
    }
    if config.listen.is_some() && !status.machines.is_empty() {
        link_secret(folders, None, true).map_err(|why| unchanged(&why))?;
    }
    Ok(())
}

/// Also if a link leads there.
fn is_same(one: &Path, other: &Path) -> bool {
    // The log itself may have been deleted.
    let real = |path: &Path| path.parent()?.canonicalize().ok();
    one == other || real(one).is_some_and(|one| Some(one) == real(other))
}

/// Asks it to, and waits until it has. Bark never kills it: it may be writing.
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
                "the node (process {0}) was asked to stop, but it has not stopped yet. It may still be writing, \
                and a slow disk takes long for that. Wait a few minutes: then it stops by itself, and the next \
                session starts another. Only if it is still there after that, `kill -KILL {0}` ends it",
                node.pid
            )
            .into());
        }
        sleep(Duration::from_millis(20)).await;
    }
    Ok(())
}
