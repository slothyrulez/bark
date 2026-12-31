//! One connection to a paired machine, and what is on its way over it. Sending and reading run beside
//! the node, so a slow machine never makes it wait.

use std::collections::HashSet;

use bark_link::{Connection, LinkError, LinkKey};
use bark_proto::{Frame, MachineKey, MessageId};
use tokio::sync::mpsc;
use tokio::task::AbortHandle;
use tokio::time::Instant;

/// How many messages, and how many receipts, are on their way to one machine without an answer.
pub const AT_ONCE: usize = 16;

/// Frames that wait to be sent. A machine that takes them more slowly loses the connection.
const BACKLOG: usize = 4 * AT_ONCE;

/// A frame from a machine, or why its connection ended.
pub struct Heard {
    pub peer: LinkKey,
    /// Of the connection, so that what comes late over one that was replaced is known.
    pub number: u64,
    pub frame: Result<Frame, LinkError>,
}

pub struct Line {
    pub number: u64,
    pub machine: MachineKey,
    pub since: Instant,
    out: mpsc::Sender<Frame>,
    /// Sent over this connection, and not answered yet.
    pub messages: HashSet<MessageId>,
    /// The last of them that has files.
    pub with_files: Option<MessageId>,
    pub receipts: HashSet<MessageId>,
    /// Refused because their mailbox was full. They wait, but do not count as on their way.
    pub full: HashSet<MessageId>,
    tasks: [AbortHandle; 2],
}

impl Line {
    /// The connection closes when this is dropped.
    pub fn open(
        connection: Connection,
        number: u64,
        machine: MachineKey,
        heard: mpsc::Sender<Heard>,
    ) -> Self {
        let peer = connection.peer();
        let (mut sender, mut receiver) = connection.split();
        let (out, mut frames) = mpsc::channel::<Frame>(BACKLOG);
        let writes = tokio::spawn(async move {
            while let Some(frame) = frames.recv().await {
                if sender.send(&frame).await.is_err() {
                    break;
                }
            }
        });
        // It reads the next frame only once the node has room for this one, and stops after an error.
        let reads = tokio::spawn(async move {
            loop {
                let frame = receiver.receive().await;
                let Ok(frame) = frame else {
                    let _ = heard
                        .send(Heard {
                            peer,
                            number,
                            frame,
                        })
                        .await;
                    break;
                };
                let frame = Ok(frame);
                if heard
                    .send(Heard {
                        peer,
                        number,
                        frame,
                    })
                    .await
                    .is_err()
                {
                    break;
                }
            }
        });
        Self {
            number,
            machine,
            since: Instant::now(),
            out,
            messages: HashSet::new(),
            with_files: None,
            receipts: HashSet::new(),
            full: HashSet::new(),
            tasks: [writes.abort_handle(), reads.abort_handle()],
        }
    }

    /// False if the machine does not take what it is sent: then the line has to be closed.
    pub fn send(&self, frame: Frame) -> bool {
        self.out.try_send(frame).is_ok()
    }
}

impl Drop for Line {
    fn drop(&mut self) {
        for task in &self.tasks {
            task.abort();
        }
    }
}
