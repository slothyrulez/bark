//! Waits for mail in the place of a session: an agent program that can run something in the background while its
//! session is idle hears of mail by the end of that, or by what it says.

use std::path::Path;
use std::time::Duration;

use tokio::time::sleep;

use crate::{Client, ClientError, Folders, Reply, Request, Unread, started_by};

/// How many senders it names.
const NAMED: usize = 5;

/// What there is to tell the session.
pub enum News {
    Mail(Unread),
    /// Somebody ran `bark test`.
    Test,
}

/// It counts as told only when the node has heard so. Whoever goes before that has told nobody, and then the next one
/// that waits hears it again.
pub struct Told {
    pub news: News,
    node: Client,
}

/// How the waiting ended.
pub enum Waited {
    Told(Told),
    /// Another one waits for the session now.
    Replaced,
    /// The session has ended, or it did not start this program.
    Orphan,
}

/// For the session of this process, which must have started this one. `program` is bark, which it starts as the node
/// if none runs, and gives `patience` for that.
pub async fn wait_for_news(
    folders: &Folders,
    program: &Path,
    patience: Duration,
    session: i32,
    conversation: Option<String>,
) -> Waited {
    let request = Request::Wait {
        session,
        conversation,
        says_heard: true,
    };
    let mut pause = Duration::from_secs(1);
    // Nobody else waits for this session, so whatever is wrong with the node, it goes on.
    while started_by(session) {
        if let Ok(mut node) = Client::connect_or_start(folders, program, patience).await {
            let news = match node.ask(&request).await {
                Ok(Reply::Unread(unread)) => Some(News::Mail(unread)),
                Ok(Reply::Test) => Some(News::Test),
                Ok(Reply::Replaced) => return Waited::Replaced,
                // It was stopped or killed after it ran well.
                Err(ClientError::Lost(_)) => {
                    pause = Duration::from_secs(1);
                    None
                }
                _ => None,
            };
            if let Some(news) = news {
                return Waited::Told(Told { news, node });
            }
        }
        sleep(pause).await;
        pause = (pause * 2).min(Duration::from_secs(30));
    }
    Waited::Orphan
}

impl Told {
    /// The session has it. If this fails, the next one that waits tells it again.
    pub async fn heard(mut self) {
        let _ = self.node.ask(&Request::Heard).await;
    }
}

impl News {
    pub fn line(&self) -> String {
        match self {
            Self::Mail(unread) => {
                let (number, from) = (unread.total(), unread.names());
                format!("bark: {number} new from {from}. The tool `inbox` lists them.")
            }
            Self::Test => {
                "bark: a test. Somebody ran `bark test` on this machine to see whether bark can wake \
                you, and it can. Tell your user in one sentence. There is nothing else to do."
                    .into()
            }
        }
    }
}

impl Unread {
    pub fn total(&self) -> usize {
        self.from.iter().map(|(_, number)| number).sum()
    }

    /// Said as names of sessions, because an agent may choose one such as `user`. One on another machine
    /// is named with the label of that machine.
    pub fn names(&self) -> String {
        let one = |(name, number): &(String, usize)| match number {
            1 => name.to_string(),
            _ => format!("{name} ({number})"),
        };
        let shown: Vec<_> = self.from.iter().take(NAMED).map(one).collect();
        let what = match self.from.len() {
            1 => "session",
            _ => "sessions",
        };
        let more = match self.from.len().saturating_sub(NAMED) {
            0 => String::new(),
            more => format!(" and {more} more"),
        };
        format!("{what} {}{more}", shown.join(", "))
    }
}
