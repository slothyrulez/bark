//! What a machine knows about its mailboxes and messages, as its node tells the sessions and the user. No
//! other machine is told this.

use std::fmt;

use serde::de::IgnoredAny;
use serde::{Deserialize, Deserializer, Serialize};

use crate::{AgentName, End, MachineKey, MachineName, Message, MessageId, Refusal, SessionName};

/// How far a message that was sent from here has come.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Sent {
    /// It waits here, and is offered to the other side until that one has it.
    Queued,
    /// The other side has it on disk.
    Delivered,
    Acked,
    Refused,
    Expired,
}

/// Why a message was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Reason {
    /// The user of this machine ended the pairing with the other one. No machine ever says this about
    /// a message, so it is not a `Refusal`.
    Unpaired,
    /// The other machine said so.
    #[serde(untagged)]
    Refused(Refusal),
}

impl From<Refusal> for Reason {
    fn from(refusal: Refusal) -> Self {
        Self::Refused(refusal)
    }
}

/// Tells a session that a message it sent was refused for good, or that its time ran out.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Notice {
    pub id: MessageId,
    pub to: SessionName,
    pub to_machine: MachineKey,
    pub end: End,
    /// Why it was refused, or why it was still here when its time ran out. `None` if that is not
    /// known.
    pub reason: Option<Reason>,
    /// The other machine said that it has it, so it may have been read. An older node leaves this out.
    #[serde(default)]
    pub delivered: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Notices {
    pub notices: Vec<Notice>,
    /// How many there are after these.
    pub more: usize,
}

/// A message that waits in a mailbox.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Waiting {
    /// Its place in the order of arrival, to list what came after it.
    pub position: i64,
    pub message: Message,
    /// It was in a list before.
    pub seen: bool,
    /// This conversation of the session has had it in full before. An older node does not say that.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub given: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Page {
    pub messages: Vec<Waiting>,
    /// How many wait after these.
    pub more: usize,
}

/// What an acknowledgement did.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Acked {
    /// The message has ended now.
    Now,
    /// It had ended already.
    Before,
    /// There is no such message in this mailbox.
    Unknown,
}

/// What a renaming did.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Renamed {
    Done,
    /// Another mailbox has that name.
    Taken,
    /// There is no such mailbox.
    Unknown,
}

/// What became of a pairing. Every mailbox hears it once.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairingNews {
    pub change: Change,
    /// What the user calls that machine.
    pub label: MachineName,
    pub machine: MachineKey,
    /// In milliseconds since 1970, by this machine's clock.
    pub at: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Change {
    Paired,
    /// It was paired before, and has another name or link key now.
    Again,
    Unpaired,
}

/// What happened to a message, as far as this machine knows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Track {
    pub id: MessageId,
    pub from: SessionName,
    pub from_machine: MachineKey,
    pub to: SessionName,
    pub to_machine: MachineKey,
    /// The length of its text.
    pub bytes: usize,
    /// With the time of each, in milliseconds since 1970 by this machine's clock.
    pub steps: Vec<(i64, Step)>,
    /// Why the message before it was not taken. This one waits for that, which keeps their order.
    pub behind: Option<Refusal>,
    /// The mailbox here that it is from. `None` for another machine's, and from an older node.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from_mailbox: Option<i64>,
    /// The mailbox here that it is in, or would get to now. `None` for another machine's, if there
    /// is none, and from an older node.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to_mailbox: Option<i64>,
    /// The message that it answers. `None` also from an older node, and for an older message.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub in_reply_to: Option<MessageId>,
    /// What all copies of one message to every session have in common, on the machine that sent
    /// them. `None` for another message, for a copy from another machine, and from an older node.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub broadcast: Option<MessageId>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Step {
    /// A session here sent it.
    Queued,
    /// Its machine did not take it, and is asked again. Only the last time is known.
    HeldBack(Refusal),
    /// Its machine has it on disk.
    Delivered,
    /// It came from another machine.
    Arrived,
    /// Its session got it for the first time.
    Listed,
    Acked,
    Expired,
    Refused(Option<Reason>),
}

/// How much is in a mailbox.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Load {
    pub name: SessionName,
    pub unread: usize,
    /// For an acknowledgement, also the unread ones.
    pub waiting: usize,
    /// Stays the same when the name changes, and is never used again. `None` from an older node.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mailbox: Option<i64>,
    /// Of its last session, which only said so. `None` also from an older node.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conversation: Option<String>,
    /// Which agent program its last session was, if that said so. `None` also from an older node, and for
    /// something that is no such word: a later bark may give it another form, and a status with one word
    /// less is better than none.
    #[serde(
        default,
        deserialize_with = "agent_if_one",
        skip_serializing_if = "Option::is_none"
    )]
    pub agent: Option<AgentName>,
}

fn agent_if_one<'de, D: Deserializer<'de>>(from: D) -> Result<Option<AgentName>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Said {
        Word(String),
        Other(IgnoredAny),
    }
    Ok(match Said::deserialize(from)? {
        Said::Word(word) => word.parse().ok(),
        Said::Other(_) => None,
    })
}

/// The messages that a session has not got yet.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Queue {
    pub to: SessionName,
    pub to_machine: MachineKey,
    pub messages: usize,
    /// When the oldest was sent, in milliseconds since 1970.
    pub since: i64,
    /// Why one of them was not taken, if that was only for now.
    pub held_back: Option<Refusal>,
    /// Whose they are. The one with the oldest message is first. Empty from an older node.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub senders: Vec<Share>,
}

/// What one sender has in a queue.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Share {
    /// Its mailbox here. `None` if there is none any more.
    pub mailbox: Option<i64>,
    /// The name of that mailbox now. Without one, the name that the messages have.
    pub name: SessionName,
    pub messages: usize,
}

/// Where the session of a mailbox works, for a mailbox that is named after that folder: nothing else tells `web` from
/// `web-2`. A folder is as private as a text, so `Debug` hides it.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Origin {
    /// To be read, not to be opened: what is not UTF-8 in it is lost.
    pub folder: String,
    /// When the session came first, in milliseconds since 1970. It may have gone and come back since. `None` if it came
    /// before bark noted that.
    pub came_at: Option<u64>,
}

impl fmt::Debug for Origin {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Origin({:?})", self.came_at)
    }
}

/// What a check of the history found.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Checked {
    /// How many rows there are.
    pub steps: usize,
    /// When the oldest was written, in milliseconds since 1970.
    pub since: Option<i64>,
    /// The first place where the chain does not fit.
    pub broken: Option<Break>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Break {
    /// The number of the row. 0 and [`Why::Changed`] is for a message whose id is none.
    pub position: i64,
    pub why: Why,
    /// The history fits by itself, but `bark log` shows something else of this message. An older node does not look, and
    /// an older bark says only the rest.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<MessageId>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Why {
    /// It is not as it was written, or does not follow from the one before.
    Changed,
    Missing,
    /// It is older than all that are kept, or newer than the last one that was written.
    Extra,
    /// The last row has another hash than the one that was noted beside the table.
    Last,
}

impl fmt::Display for Break {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(message) = self.message {
            let what = match self.why {
                Why::Missing => "is in the history, but not in `bark log`",
                Why::Extra => "is in `bark log`, but not in the history",
                Why::Changed | Why::Last => "is not in `bark log` as the history has it",
            };
            return write!(f, "message {message} {what}");
        }
        if (self.position, self.why) == (0, Why::Changed) {
            return f.write_str("a message in `bark log` has an id that is none");
        }
        let what = match self.why {
            Why::Changed => "was changed, or does not follow from the one before",
            Why::Missing => "is missing",
            Why::Extra => "is not from bark",
            Why::Last => "is not the one that bark wrote last",
        };
        write!(f, "step {} {what}", self.position)
    }
}
