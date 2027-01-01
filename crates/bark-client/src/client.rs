use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};
use std::process::{ExitStatus, Stdio};
use std::time::Duration;

use bark_proto::Waiting;
use serde::Deserialize;
use serde_json::Value;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixStream;
use tokio::process::{Child, Command};
use tokio::time::{Instant, sleep};

use crate::local::{ALREADY_RUNNING, NOT_KNOWN, check, line};
use crate::{Folders, Process, Reply, Request};

#[derive(Debug, thiserror::Error)]
pub enum ClientError {
    #[error("the node is not running")]
    NotRunning,
    #[error("the node cannot start: {0}")]
    Broken(String),
    #[error("the node did not start in time")]
    Silent,
    #[error("refused to use {}: {reason}", crate::shown::path(path))]
    Stranger { path: PathBuf, reason: String },
    /// It may or may not have done what it was asked.
    #[error("lost the connection to the node: {0}")]
    Lost(#[from] io::Error),
    #[error("the node refused: {0}")]
    Refused(String),
    #[error("the node is another version of bark: restart it")]
    OtherVersion,
}

/// A connection to the node.
#[derive(Debug)]
pub struct Client {
    stream: BufReader<UnixStream>,
    /// A reply is still to come. If nobody waits for it any more, it must not be taken for the next.
    waiting: bool,
    /// The last request, as an older node got it.
    older: Option<Request>,
}

impl Client {
    /// To a node that runs.
    pub async fn connect(folders: &Folders) -> Result<Self, ClientError> {
        let path = folders.socket();
        let stream = match UnixStream::connect(&path).await {
            Ok(stream) => stream,
            // No socket, or one left by a node that was killed.
            Err(error)
                if matches!(
                    error.kind(),
                    ErrorKind::NotFound | ErrorKind::ConnectionRefused
                ) =>
            {
                return Err(ClientError::NotRunning);
            }
            Err(error) => return Err(error.into()),
        };
        check(&stream).map_err(|reason| ClientError::Stranger { path, reason })?;
        Ok(Self {
            stream: BufReader::new(stream),
            waiting: false,
            older: None,
        })
    }

    /// Starts the node first if none runs, with `program`, which is bark itself. Others may do the
    /// same at the same time: one of the nodes stays. Gives up after `patience`.
    pub async fn connect_or_start(
        folders: &Folders,
        program: &Path,
        patience: Duration,
    ) -> Result<Self, ClientError> {
        let until = Instant::now() + patience;
        let mut node: Option<Child> = None;
        let mut other_runs = None;
        loop {
            match Self::connect(folders).await {
                Err(ClientError::NotRunning) => {}
                result => return result,
            }
            if Instant::now() >= until {
                return Err(other_runs.map_or(ClientError::Silent, ClientError::Broken));
            }
            match &mut node {
                None => node = Some(start(folders, program)?),
                Some(child) => match child.try_wait()? {
                    None => {}
                    // That one is still starting, or is about to stop. If not, its socket is gone.
                    Some(status) if status.code() == Some(ALREADY_RUNNING.into()) => {
                        other_runs = Some(last_words(child, status).await?);
                        node = None;
                        sleep(Duration::from_millis(100)).await;
                    }
                    // It did run. If it is gone again, start another.
                    Some(status) if status.success() => node = None,
                    Some(status) => {
                        return Err(ClientError::Broken(last_words(child, status).await?));
                    }
                },
            }
            sleep(Duration::from_millis(10)).await;
        }
    }

    /// After an error, or when this was dropped before it was ready, connect again.
    pub async fn ask(&mut self, first: &Request) -> Result<Reply, ClientError> {
        self.older = None;
        let mut reply = self.ask_once(first).await?;
        let mut older = first.for_older();
        // After an update an older node may run on. It refuses what it does not know.
        while let (Reply::Failed(why), Some(request)) = (&reply, &older)
            && why.starts_with(NOT_KNOWN)
        {
            self.older = first.with_older_ids();
            reply = self.ask_once(request).await?;
            if let (Request::Broadcast { .. }, Reply::Rejected(why)) = (&request, &mut reply) {
                why.push_str(
                    ". Paired machines were not asked, because the node is older than this session",
                );
            }
            older = request.for_older();
        }
        Ok(reply)
    }

    /// The last request as an older node may have kept it, if that is another one. When its answer was lost, this is to be
    /// asked again: a newer node may run by then, and would not know that it is the same.
    pub fn older(self) -> Option<Request> {
        self.older
    }

    async fn ask_once(&mut self, request: &Request) -> Result<Reply, ClientError> {
        if std::mem::replace(&mut self.waiting, true) {
            return Err(io::Error::other("an earlier request was cut short").into());
        }
        self.stream.write_all(&line(request)).await?;
        let mut reply = Vec::new();
        self.stream.read_until(b'\n', &mut reply).await?;
        if reply.last() != Some(&b'\n') {
            return Err(io::Error::from(ErrorKind::UnexpectedEof).into());
        }
        // It was all read, so the connection goes on, whatever it says.
        self.waiting = false;
        let understood = serde_json::from_slice(&reply).ok();
        let understood = understood.or_else(|| without_newer(&reply));
        understood.ok_or(ClientError::OtherVersion)
    }

    /// The node itself, as the system knows it. An older one says no more of itself.
    pub fn node(&self) -> Option<Process> {
        let peer = self.stream.get_ref().peer_cred().ok()?;
        Process::with(peer.pid()?)
    }

    /// Ready when the node is gone. Only while no reply is to come.
    pub async fn closed(&mut self) {
        let mut rest = Vec::new();
        let _ = self.stream.read_to_end(&mut rest).await;
    }
}

/// An `Inbox` without the messages that this version cannot read, so that they do not hide the others.
/// Only their positions are kept. With an id, somebody could end a message that nobody has read.
fn without_newer(reply: &[u8]) -> Option<Reply> {
    let mut reply: Value = serde_json::from_slice(reply).ok()?;
    let messages = reply.pointer_mut("/inbox/page/messages")?.as_array_mut()?;
    let mut unknown = Vec::new();
    messages.retain(|waiting| {
        let is_known = Waiting::deserialize(waiting).is_ok();
        if !is_known {
            unknown.push(waiting["position"].as_i64());
        }
        is_known
    });
    let unknown = unknown.into_iter().collect::<Option<Vec<_>>>()?;
    let mut reply = serde_json::from_value(reply).ok()?;
    if let Reply::Inbox { newer, .. } = &mut reply {
        *newer = unknown;
    }
    Some(reply)
}

/// Why a node stopped.
async fn last_words(node: &mut Child, status: ExitStatus) -> io::Result<String> {
    let mut said = String::new();
    if let Some(stderr) = &mut node.stderr {
        stderr.read_to_string(&mut said).await?;
    }
    Ok(match said.trim() {
        "" => status.to_string(),
        said => said.into(),
    })
}

/// How long the node that was faster may take until it answers. Whoever started the other one waits
/// that long before it hears that none started.
const OTHER_STARTS: Duration = Duration::from_secs(2);

/// Starts a node and waits until it runs, for a program that does only this and then ends. So the
/// node is no child of whoever wanted it: Claude Code ends its hooks with all their children. Nor does
/// it keep their pipes: ssh and scripts wait until those are closed.
pub async fn launch(folders: &Folders, program: &Path) -> io::Result<ExitStatus> {
    let mut node = Command::new(program)
        .args(["node", "--background"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .spawn()?;
    let mut gives_up = None;
    loop {
        let ended = node.try_wait()?;
        // Another node may have been faster, so that this one ended. Then a node runs all the same. It
        // may not listen yet: in a new place it makes its keys and its database first.
        let other_runs = ended.is_some_and(|it| it.code() == Some(ALREADY_RUNNING.into()));
        if (ended.is_none() || other_runs) && Client::connect(folders).await.is_ok() {
            return Ok(ExitStatus::default());
        }
        if let Some(status) = ended {
            let until = *gives_up.get_or_insert_with(|| Instant::now() + OTHER_STARTS);
            if !other_runs || Instant::now() >= until {
                return Ok(status);
            }
        }
        sleep(Duration::from_millis(10)).await;
    }
}

/// It outlives this process, and is in no folder that someone may want to remove.
fn start(folders: &Folders, program: &Path) -> Result<Child, ClientError> {
    let node = Command::new(program)
        .arg("start-node")
        .env("BARK_CONFIG_DIR", &folders.config)
        .env("BARK_DATA_DIR", &folders.data)
        .env("BARK_RUNTIME_DIR", &folders.runtime)
        .current_dir("/")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn();
    node.map_err(|error| ClientError::Broken(format!("{}: {error}", crate::shown::path(program))))
}
