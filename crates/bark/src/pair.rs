//! `bark invite`, `bark join` and `bark unpair`. Only the user pairs machines, so no session has a tool
//! for it.

use std::time::Duration;

use bark_node::{
    Client, Folders, MachineKey, MachineName, PairingCode, Reply, Request, unexpected,
};
use tokio::time::timeout;

use crate::report::{Done, ask, print, slow, unsure};

/// How long to wait for the node, which may still have to start.
const PATIENCE: Duration = Duration::from_secs(10);

/// The node gives up on the other machine before that.
const JOINING: Duration = Duration::from_secs(20);

#[tokio::main(flavor = "current_thread")]
pub async fn invite(label: MachineName) -> Done {
    let mut node = node().await?;
    let code = match timeout(PATIENCE, node.ask(&Request::Invite(label.clone()))).await {
        Ok(reply) => match reply? {
            Reply::Invited(code) => code,
            other => return Err(said(other)),
        },
        // It takes the code back when this connection ends.
        Err(_) => return Err(slow(PATIENCE).into()),
    };
    let _ = print(&format!(
        "Run this on {label} within 10 minutes, with the name that this machine gets there:\n\n  \
         bark join {} NAME\n\nWhoever has the code can pair, once. Ctrl-C takes it back. \
         Waiting...\n",
        code.as_str()
    ))?;
    loop {
        match node.ask(&Request::Invited).await? {
            Reply::NotYet(what) => {
                let _ = print(&format!("Still waiting: {what}.\n"))?;
            }
            Reply::Paired {
                label,
                key,
                is_confirmed,
            } => return paired(&label, key, is_confirmed),
            other => return Err(said(other)),
        }
    }
}

#[tokio::main(flavor = "current_thread")]
pub async fn join(code: PairingCode, label: MachineName) -> Done {
    let mut node = node().await?;
    let request = Request::Join { code, label };
    match timeout(JOINING, node.ask(&request)).await {
        Ok(reply) => match reply? {
            Reply::Paired {
                label,
                key,
                is_confirmed,
            } => paired(&label, key, is_confirmed),
            other => Err(said(other)),
        },
        Err(_) => Err(unsure(JOINING).into()),
    }
}

pub fn unpair(label: MachineName) -> Done {
    match ask(&Request::Unpair(label.clone()))? {
        Reply::Unpaired => print(&format!(
            "{label} is not paired any more. Run `bark unpair` there too.\n"
        )),
        other => Err(said(other)),
    }
}

fn paired(label: &MachineName, key: MachineKey, is_confirmed: bool) -> Done {
    let doubt = match is_confirmed {
        true => "",
        false => " It did not say that it stored that too: check with `bark peers` there.",
    };
    print(&format!(
        "Paired with {label}. Its key is {key}, as `bark status` says there.{doubt}\n"
    ))
}

async fn node() -> Result<Client, Box<dyn std::error::Error>> {
    let folders = Folders::locate(|name| std::env::var_os(name))?;
    let program = std::env::current_exe()?;
    Ok(Client::connect_or_start(&folders, &program, PATIENCE).await?)
}

/// Why not, in the node's own words.
fn said(reply: Reply) -> Box<dyn std::error::Error> {
    match reply {
        Reply::Rejected(why) => why.into(),
        other => unexpected(other).into(),
    }
}
