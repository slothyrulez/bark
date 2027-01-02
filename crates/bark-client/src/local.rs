//! What the node and its clients on this machine say to each other: one JSON value per line, and
//! one reply for each request. Both sides are the same user's.

use std::ffi::OsString;
use std::net::SocketAddr;
use std::{fmt, io};

use bark_proto::{
    Acked, AgentName, Break, Change, Checked, ContentType, Load, MachineKey, MachineName,
    MailboxId, MessageId, Notices, Origin, Page, PairingNews, Presence, Queue, Reason, Renamed,
    Sent, SessionAddress, SessionName, Text, Track,
};
use serde::{Deserialize, Serialize};
use tokio::net::UnixStream;

use crate::Process;

/// The exit code of a node that stopped because another one runs.
pub const ALREADY_RUNNING: u8 = 3;

/// How the answer to an unknown request begins. Older nodes say it too, so it must stay the same.
pub const NOT_KNOWN: &str = "not a request that this version of bark knows";

/// A connection is a session. It has no mailbox before `Enter`, and leaves it when it closes. So no
/// other request names the session it speaks for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Request {
    Enter {
        /// An `OsString`, because a path need not be UTF-8.
        folder: OsString,
        /// The mailbox it had, if the node was started again meanwhile.
        before: Option<SessionName>,
        /// What it goes on with, if it knows. It gets the mailbox back that this one had.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        conversation: Option<String>,
        /// The process that only shows this session now, if it has moved to the background. It gets the
        /// mailbox that this one has. A node that does not know this refuses it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        window: Option<Process>,
        /// Which agent program the session is, if bark knows the one that started it. In bark's own word
        /// for it, never in that program's. The mailbox has it from then on, and none if this is left out.
        /// A node that does not know this refuses it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        agent: Option<AgentName>,
        /// Its parent serves other sessions too, so that is not the session: it lasts as long as the process on
        /// this connection. A node that does not know this refuses it.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        shares_parent: bool,
        /// `None` if it could not read them. A node that does not know this refuses it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        starters: Option<Starters>,
        /// Its server was started for this conversation and for no other. So no hook of its process gives it another one: that
        /// hook is of a session that is still to come. A node that does not know this refuses it.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        is_certain: bool,
    },
    /// All of it is done, or nothing. Asked again with the same ids, it sends nothing again.
    Send {
        /// Each one gets a message of its own, with this id. A name without a machine is on this one.
        to: Vec<(SessionAddress, MessageId)>,
        text: Text,
        content_type: Option<ContentType>,
        /// Also acknowledges that message.
        in_reply_to: Option<MessageId>,
        /// Passes on that message from the sender's mailbox, as its author wrote it. The text is a
        /// comment on it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        forward: Option<MessageId>,
        /// It wakes nobody. A node that does not know this refuses it, so nobody is woken after all.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        no_hurry: bool,
        /// Those of `to` that are only told: these copies wake nobody. A node that does not know this refuses it.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        quiet: Vec<MessageId>,
    },
    /// The same with files, for sessions on this machine. The reply comes when all of them were copied, which may take a
    /// while. Who leaves before that has sent nothing. A node that does not know this refuses it.
    SendFiles {
        to: Vec<(SessionAddress, MessageId)>,
        text: Text,
        content_type: Option<ContentType>,
        in_reply_to: Option<MessageId>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        no_hurry: bool,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        quiet: Vec<MessageId>,
        files: FromFolder,
    },
    /// To every other session that is connected now, on this machine and on the paired ones. All of it is
    /// done, or nothing. Asked again with the same id, it sends nothing again, and tells about the same
    /// copies. The reply may take a second.
    ToAll {
        id: MessageId,
        text: Text,
        content_type: Option<ContentType>,
    },
    /// The same on this machine alone, from a session that is older than `ToAll`.
    Broadcast {
        id: MessageId,
        text: Text,
        content_type: Option<ContentType>,
    },
    Who,
    /// The same, and the answer has the id of each mailbox. Not in the answer to `Who`: an older session refuses a field that
    /// it does not know. A node that does not know this refuses it, and is asked the other one.
    Mailboxes,
    /// What the paired machines say about their sessions. The reply may take a second. Apart from
    /// `Who`, which every session asks when it starts, also one that is older than this.
    Elsewhere,
    /// The same, with the ids, as `Mailboxes`.
    MailboxesElsewhere,
    /// Whose name belongs to another mailbox now, of those that wrote a message. What another machine does not say within
    /// a second is not in the reply. A node that does not know this refuses it.
    NewOwners(Vec<Writer>),
    Inbox {
        /// The position of the last message that it has. 0 is the start.
        after: i64,
    },
    /// One message of the mailbox, in full, whether or not it was listed before. The reply is as for `Inbox`. A node that does
    /// not know this refuses it.
    InFull(MessageId),
    /// Ends messages that `Inbox` has listed, and notices that were shown.
    Ack(Vec<MessageId>),
    Rename(SessionName),
    /// From a hook, which has no mailbox. The reply comes when there is mail for the session that it
    /// has not been told about, or when another hook takes over.
    Wait {
        /// The process of the session. It must have started the hook.
        session: i32,
        /// Which one the session has now. It changes while the session runs, and only hooks hear of it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        conversation: Option<String>,
        /// It says `Heard` once it has the answer. If it goes without that, the next hook gets the
        /// answer. Otherwise only an answer that was not read counts as unheard, which a Mac does not
        /// tell.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        says_heard: bool,
    },
    Heard,
    /// From the server of a session, on a second connection that has no mailbox: the first one is for the
    /// session's tools. The reply comes when there is mail for the mailbox of that session that it has not
    /// been told about, as for a hook, or when a newer connection takes over. It says `Heard` once the session
    /// was woken or could not be: if it goes without that, the next one gets the answer. Nothing here says which
    /// session: the node takes the one of the process that asks. A node that does not know this refuses it.
    WaitForMail,
    /// The same, and the answer also says which one is the newest that is to wake. Not in the answer to `WaitForMail`: an older
    /// server refuses a field that it does not know, and would wake its session no more. A node that does not know this
    /// refuses it, and is asked the other one.
    WaitForNewestMail,
    /// From the server of a session too, on such a second connection: as far as it knows, nothing wakes its
    /// session. That holds as long as this waits. The reply comes when a newer connection says the same, or when
    /// it is over: for `NoHook` when a hook of the session has reported, which it may have done before, and for
    /// `Extension` when one waits. A node that does not know this refuses it.
    NothingWakes(Unwoken),
    /// Which agent program the session is, which it may learn only after it entered. The mailbox of this
    /// connection gets the word, and the answer is `Noted`. Not a part of `Enter` alone: a session must
    /// not wait for the word before it can be reached.
    Agent(AgentName),
    /// Which conversation the session on this connection has now, as its own calls say. It may change while the
    /// session runs. The answer is `Noted`, or `Entered` if that conversation has another mailbox, where the
    /// session is from then on.
    Conversation(String),
    /// From a hook too. This changes nothing. The news of pairings in the answer come again until it says
    /// `Heard`. One process may have several sessions: with a `conversation` it is about the one that has that now, and
    /// there is nothing to say if none has.
    Unread {
        session: i32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        conversation: Option<String>,
    },
    /// From a hook too, which does not wait: which conversation the session has now. If that one has another mailbox,
    /// the session is there from then on, and `Unread` says so. The answer is `Noted`. A node that does not know this
    /// refuses it.
    InConversation {
        session: i32,
        conversation: String,
    },
    /// From a hook too, or from what waits like one: it runs in this session. That is all, so nothing counts as
    /// told, and nobody who waits is replaced. The answer is `Noted`. A node that does not know this refuses it.
    Runs {
        session: i32,
    },
    /// From what waits like a hook: it has woken this session several times and could not make sure that any of it was
    /// told, so it does not any more. It waits, and holds as long as that, as `NothingWakes` for `Extension`, with the
    /// same answers. A node that does not know this refuses it.
    GaveUp {
        session: i32,
    },
    /// From a hook too: what Claude Code calls the session, if somebody gave it that name. The mailbox
    /// gets it, unless its own was chosen.
    Titled {
        session: i32,
        title: String,
    },
    /// The same from a hook that waits: it cannot say anything to the session without waking it. So the session hears its
    /// new name at the next prompt, in the answer to `Titled`, or to `Unread` if the hook there knows no title. The answer is `Noted`, also if nothing
    /// changed, and `Failed` as long as the session has no mailbox. A node that does not know this refuses it.
    Called {
        session: i32,
        /// The title is that of this conversation, and the session may have the mailbox of another one until `Wait` says
        /// this one. Until then the answer is `Failed` too.
        conversation: String,
        title: String,
    },
    /// Whether the mailbox that it entered is one that its session had before, maybe with another name.
    IsBack,
    /// For the user, as `Log` is. Neither needs a mailbox, changes anything or holds a text.
    Status,
    /// Not a part of `Status`, because an older `bark status` refuses a field that it does not know.
    Processes,
    /// The sessions that nothing wakes, as far as their servers say so. Not a part of `Status` or `Who`, for the
    /// same reason.
    Unwoken,
    /// The number of the newest step of any message. Not a part of `Status`, for the same reason.
    LastStep,
    /// The mailboxes whose session has ended, and which of these messages from this machine lie in one. `Away` does
    /// not say that: after a start of the node, a session that runs is away until it connects again.
    Ended(Vec<MessageId>),
    /// Which bark the node is. Not in `Status`, which an older command could not read any more then.
    Version,
    Log {
        /// Only the messages with this id.
        id: Option<MessageId>,
        /// The newest ones.
        at_most: usize,
    },
    /// Checks the whole history of steps now.
    Check,
    /// Wakes that idle session, without a message. The reply comes when its hook has said `Heard`.
    Test(SessionName),
    /// The other machine gets this name here. The reply is the code for it. The invite ends with this
    /// connection, and when there is another one.
    Invite(MachineName),
    /// Whether the machine that this connection invited has joined. The reply comes when there is
    /// something to say.
    Invited,
    /// Pairs with the machine that made the code, which gets this name here.
    Join {
        code: PairingCode,
        label: MachineName,
    },
    Unpair(MachineName),
}

impl Request {
    /// The same for a node from before there was a `conversation`, if this has one. To all is to all on
    /// this machine there.
    pub(crate) fn for_older(&self) -> Option<Self> {
        if let Some(older) = self.with_older_ids() {
            return Some(older);
        }
        if let Self::ToAll {
            id,
            text,
            content_type,
        } = self
        {
            return Some(Self::Broadcast {
                id: *id,
                text: text.clone(),
                content_type: content_type.clone(),
            });
        }
        match self {
            Self::WaitForNewestMail => return Some(Self::WaitForMail),
            Self::Mailboxes => return Some(Self::Who),
            Self::MailboxesElsewhere => return Some(Self::Elsewhere),
            _ => {}
        }
        let mut older = self.clone();
        // The newest part goes first.
        if let Self::Wait { says_heard, .. } = &mut older
            && std::mem::take(says_heard)
        {
            return Some(older);
        }
        if let Self::Enter {
            is_certain,
            starters,
            shares_parent,
            agent,
            window,
            ..
        } = &mut older
            && (std::mem::take(is_certain)
                || starters.take().is_some()
                || std::mem::take(shares_parent)
                || agent.take().is_some()
                || window.take().is_some())
        {
            return Some(older);
        }
        let (Self::Enter { conversation, .. }
        | Self::Wait { conversation, .. }
        | Self::Unread { conversation, .. }) = &mut older
        else {
            return None;
        };
        conversation.take().map(|_| older)
    }

    /// With ids that a node from before `bark/5` takes, if it has others. Its answer has those too.
    pub(crate) fn with_older_ids(&self) -> Option<Self> {
        let mut older = self.clone();
        let (mut one, mut several, mut quiet) = (None, None, None);
        match &mut older {
            Self::Send { to, quiet: its, .. } | Self::SendFiles { to, quiet: its, .. } => {
                (several, quiet) = (Some(to), Some(its));
            }
            Self::ToAll { id, .. } | Self::Broadcast { id, .. } => one = Some(id),
            _ => return None,
        }
        let several = several.into_iter().flatten().map(|(_, id)| id);
        let quiet = quiet.into_iter().flatten();
        for id in one.into_iter().chain(several).chain(quiet) {
            *id = id.for_older();
        }
        (older != *self).then_some(older)
    }

    /// Whether it is about which machines are paired.
    pub fn pairs(&self) -> bool {
        matches!(
            self,
            Self::Invite(_) | Self::Invited | Self::Join { .. } | Self::Unpair(_)
        )
    }
}

/// A mailbox as a message names it: its machine, the name that it had then, and its id.
pub type Writer = (MachineKey, SessionName, MailboxId);

/// Files of a session, in the folder that it works in. A path is as private as a text, so `Debug` hides it.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FromFolder {
    pub folder: OsString,
    /// Which one that was when the session started: its disk, and its number there. `None` if nobody could tell.
    pub is: Option<(u64, u64)>,
    /// Of files and folders, from that folder on or from the root of the disk.
    pub paths: Vec<String>,
}

impl fmt::Debug for FromFolder {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "FromFolder({} paths)", self.paths.len())
    }
}

/// What was in a folder that was sent, and does not go with it. A name is as private as a text, so `Debug` hides it.
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LeftOut {
    /// The first ones, as they can be shown.
    pub names: Vec<String>,
    pub more: usize,
}

impl fmt::Debug for LeftOut {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "LeftOut({} names and {} more)",
            self.names.len(),
            self.more
        )
    }
}

/// What is above the server that asks for a mailbox, as that noted it at its start: when one of them ends, the system gives
/// what it started another parent. Which processes they are counts only once they have ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Starters {
    /// The server itself. In a container it sees other pids than a node outside, and then the node uses nothing of this.
    pub server: Process,
    /// What started the server: its session, or what several sessions share.
    pub of_server: Process,
    /// What started the session. **That this is here says that the session stands for its conversation:** whoever started it
    /// closes it when it starts the next one for that. So the next one gets the mailbox also while this one still ends.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub of_session: Option<Process>,
}

/// Why nothing wakes a session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Unwoken {
    /// Its agent program would run the hooks of bark, and none has reported. A node that started after the session
    /// cannot know that, and does not count it.
    NoHook,
    /// The extension for its agent program does not wake it, its user turned that off, or what wakes the others does not run in it.
    Extension,
}

/// What a paired machine says about its sessions.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Elsewhere {
    NotConnected,
    /// It is connected, but did not say it in time.
    Silent,
    Sessions {
        sessions: Vec<(SessionName, Presence)>,
        /// How many it has besides these.
        more: u32,
    },
    /// The same with the id of each, as it says. Only for `MailboxesElsewhere`.
    Mailboxes {
        mailboxes: Vec<(SessionName, Presence, MailboxId)>,
        more: u32,
    },
}

impl Elsewhere {
    /// For a session that does not know that there are ids.
    #[must_use]
    pub fn without_ids(self) -> Self {
        match self {
            Self::Mailboxes { mailboxes, more } => {
                let sessions = mailboxes.into_iter().map(|(name, is, _)| (name, is));
                let sessions = sessions.collect();
                Self::Sessions { sessions, more }
            }
            other => other,
        }
    }
}

/// Why no session on a paired machine gets a broadcast, or maybe not all of them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Missed {
    NotConnected,
    /// It is connected, but did not say in time which sessions it has.
    Silent,
    NoSession,
    /// With its sessions, the broadcast would go to more than are allowed.
    TooMany,
    /// Those that it named get it. Others may run there that were not back yet after its start.
    JustConnected,
    /// It was sent before, and only the copies are kept: some may get it.
    Unknown,
}

/// What `bark invite` shows and `bark join` takes. Whoever has it can pair, so `Debug` hides it.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct PairingCode(String);

impl PairingCode {
    pub fn new(code: String) -> Self {
        Self(code)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for PairingCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("PairingCode(hidden)")
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Reply {
    Entered(SessionName),
    /// The same, for a session that got the mailbox of its window just now.
    WentOn(SessionName),
    Who {
        name: SessionName,
        /// Every other mailbox.
        others: Vec<(SessionName, Presence)>,
    },
    /// The answer to `Mailboxes`.
    Mailboxes {
        own: (SessionName, MailboxId),
        /// Every other one.
        others: Vec<(SessionName, Presence, MailboxId)>,
        /// Of those of `others` whose session runs and that are named after their folder. Another machine never gets these.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        origins: Vec<(SessionName, Origin)>,
    },
    /// The paired machines, by label.
    Elsewhere(Vec<(MachineName, Elsewhere)>),
    /// Those of the ones in `NewOwners` whose name has another mailbox now.
    NewOwners(Vec<Writer>),
    Sent {
        /// One for each recipient, in the same order.
        outcomes: Vec<Outcome>,
        /// What the acknowledgement did, for a reply.
        answered: Option<Acked>,
        /// It comes after too many replies in a row, so it wakes nobody. Left out when it does not: a
        /// session's MCP server may be older than the node.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        too_deep: bool,
        /// Only for `SendFiles`, and only if something did not go along: an older session does not know it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        left_out: Option<LeftOut>,
    },
    /// The answer to `ToAll`.
    ToAll {
        /// Who gets a copy, and what became of it so far.
        copies: Vec<(SessionAddress, Outcome)>,
        /// The paired machines on which nobody gets one, or maybe not everybody.
        missed: Vec<(MachineName, Missed)>,
    },
    /// Who got a copy, and what became of it.
    Broadcast(Vec<(SessionName, Outcome)>),
    Inbox {
        /// This one, to tell its messages from those of others.
        machine: MachineKey,
        page: Page,
        /// Only with the start of the mailbox.
        notices: Notices,
        /// Only with the start of the mailbox, and only once: they count as seen now.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        pairings: Vec<PairingNews>,
        /// What the user calls the paired machines that the messages and notices name.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        labels: Vec<(MachineKey, MachineName)>,
        /// The positions of those that only a newer version of bark can read. The client finds them, the
        /// node does not send this.
        #[serde(skip)]
        newer: Vec<i64>,
    },
    /// One for each id, in the same order.
    Acked(Vec<Acked>),
    Renamed(Renamed),
    /// The new name, if it changed or the session has not heard it yet.
    Titled(Option<SessionName>),
    IsBack(bool),
    Unread(Unread),
    /// Another hook waits for the session now.
    Replaced,
    /// The answer to `Heard` and to `Agent`, and to a test that was heard.
    Noted,
    /// To a hook: somebody wants to see whether it wakes its session.
    Test,
    Status(Status),
    /// The Claude Code session in each mailbox that has one, where it is known.
    Processes(Vec<(SessionName, Process)>),
    Unwoken(Vec<(SessionName, Unwoken)>),
    /// It only goes up. Whoever saw the same number before has missed no step.
    LastStep(i64),
    Ended {
        sessions: Vec<SessionName>,
        messages: Vec<MessageId>,
    },
    Version(String),
    /// The oldest first.
    Log(Vec<Track>),
    Checked(Checked),
    Invited(PairingCode),
    /// Something that the user should know, but it is not over. Ask again.
    NotYet(String),
    Paired {
        label: MachineName,
        key: MachineKey,
        /// Whether the other machine has said that it stored the pairing too.
        is_confirmed: bool,
    },
    Unpaired,
    /// Something in the request is wrong. Nothing was done, and asking again does not help, unless the text says so.
    Rejected(String),
    /// Why it failed. Only an `Ack` may have done a part of it.
    Failed(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Status {
    pub machine: MachineKey,
    pub mailboxes: Vec<(Load, Presence)>,
    pub queues: Vec<Queue>,
    /// The file that a node in the background writes its log to, or why it has none.
    pub log: Option<Result<String, String>>,
    /// `None` from an older node.
    pub history: Option<History>,
    /// The paired ones, by name.
    #[serde(default)]
    pub machines: Vec<Machine>,
    /// `None` from an older node.
    pub link: Option<LinkState>,
}

/// A paired machine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Machine {
    pub label: MachineName,
    pub key: MachineKey,
    pub address: SocketAddr,
    pub is_connected: bool,
    /// Why the last dial failed, while it is not connected. Left out by an older node.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
    /// In milliseconds since 1970. Left out by an older node.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub since: Option<i64>,
}

/// The link to other machines.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LinkState {
    /// The configuration names no address to listen on.
    Off,
    Open(SocketAddr),
    /// Why not. The node tries again.
    Closed(String),
}

/// The history of steps, which only grows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct History {
    pub steps: usize,
    /// When the oldest one was, in milliseconds since 1970.
    pub since: Option<i64>,
    /// When it was last checked, and where it was broken then. `None` if that failed.
    pub checked: Option<(i64, Option<Break>)>,
}

/// Never what a message says: a hook shows this to the agent as if bark said it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Unread {
    /// Who wrote, and how many messages: `api` here, `api@laptop` on a paired machine.
    pub from: Vec<(String, usize)>,
    /// How many messages of the session ended unread, without a notice being shown.
    pub notices: usize,
    /// How many messages and notices the session has listed, but not acknowledged. 0 also when a hook has
    /// mentioned them a short time ago. Left out when 0: a hook that waits may be older than the node, and
    /// must understand its answer.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub listed: usize,
    /// What became of pairings that the session has not listed yet.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pairings: Vec<(Change, MachineName)>,
    /// The session moved to the background with its mailbox, and has not heard it yet.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub went_on: bool,
    /// The session goes on with a conversation that had a mailbox before, so that is its mailbox now. This is
    /// its name, if it has not heard it yet.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub went_to: Option<SessionName>,
    /// The name that the mailbox got after the title of its session, if that has not heard it yet.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub titled: Option<SessionName>,
    /// The position of the newest message among these that is to wake. A later one has a higher position, also after
    /// others have ended. Only for `WaitForNewestMail`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub newest: Option<i64>,
}

fn is_zero(number: &usize) -> bool {
    *number == 0
}

/// What has become of a message by the time the node answers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Outcome {
    /// If two names lead to one mailbox, it gets one copy.
    pub id: MessageId,
    pub state: Sent,
    /// Why, if it was refused or has to wait.
    pub reason: Option<Reason>,
}

/// Whether the other side of a connection may talk to us: only the same user, not even root, and
/// nobody whom the system cannot name.
pub fn admit(other: io::Result<u32>, own: u32) -> Result<(), String> {
    match other {
        Ok(uid) if uid == own => Ok(()),
        Ok(uid) => Err(format!("user {uid} is on the other side of the socket")),
        Err(error) => Err(format!("cannot tell who is on the socket: {error}")),
    }
}

pub fn check(stream: &UnixStream) -> Result<(), String> {
    let other = stream.peer_cred().map(|other| other.uid());
    admit(other, rustix::process::geteuid().as_raw())
}

pub fn line(value: &impl Serialize) -> Vec<u8> {
    let mut line = serde_json::to_vec(value).expect("it holds only what JSON can");
    line.push(b'\n');
    line
}
