//! What a program needs to talk to the node of its machine: where that is, what one can ask it, and a
//! connection. It knows neither the database nor the network.

#![deny(clippy::disallowed_methods)]

mod ask;
mod client;
mod files;
mod folders;
mod local;
pub mod own;
pub mod plugin;
mod process;
mod program;
pub mod received;
pub mod session;
pub mod setup;
pub mod shown;
pub mod switch;
mod tries;
mod unread;
mod version;
mod wait;
mod waiter;
mod words;

pub use ask::{
    ASK_SLACK, Answer, NoVersion, STATE_PATIENCE, STATE_READS, STATE_WITHIN, Unanswered,
    WAKE_PATIENCE, WOULD_WAKE_PATIENCE, ask, ask_while, state_fits, tell, version_of,
};
pub use client::{Client, ClientError, launch};
pub use files::{NoTable, NotRead, read_file, same_file, same_program, table};
pub use folders::{Exposed, FolderError, Folders, open_private, runtime_in};
pub use local::{
    ALREADY_RUNNING, Elsewhere, FromFolder, History, LeftOut, LinkState, Machine, Missed,
    NOT_KNOWN, Outcome, PairingCode, Reply, Request, Starters, Status, Unread, Unwoken, Writer,
    admit, check, line,
};
pub use process::{Holder, Process, started_by};
pub use program::on_path;
pub use tries::{NOT_YET, Tries, Try};
pub use unread::says_unread;
pub use version::{
    CONTRACT, EXTENSION, NOT_INSTALLED, NOTHING_TO_DO, VERSION, WAKE_NOT_YET, WAKE_OFF, is_uuid,
    is_version,
};
pub use wait::{NAMED, News, Told, Waited, says_that_it_gave_up, says_that_it_runs, wait_for_news};
pub use waiter::{Waits, waits};
pub use words::{
    CALL_INBOX, NOT_TYPED, WENT_ON, ago, before_now, before_prompt, named_now, unexpected, went_to,
};

// Parts of requests and replies.
pub use bark_proto::{
    Acked, Address, AgentName, Break, Broadcast, Change, Checked, ContentType, DEPTH_MAX, End,
    Load, MachineKey, MachineName, MailboxId, Message, MessageId, NAME_MAX, Notice, Notices,
    Origin, Page, PairingNews, Presence, Queue, Reason, Refusal, Renamed, Sent, SessionAddress,
    SessionName, Share, Step, Text, Track, Waiting, Why, is_invisible,
};
