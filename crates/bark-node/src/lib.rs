//! The daemon that owns all state: store, link and local socket.

mod address;
mod asking;
mod client;
mod config;
mod folders;
mod key;
mod line;
mod local;
mod log;
mod machines;
mod node;
mod process;
mod sleep;

pub use address::has_address;
pub use client::{Client, ClientError, launch};
pub use config::{Config, ConfigError};
pub use folders::{Exposed, FolderError, Folders, open_private, runtime_in};
pub use key::{KeyError, link_secret, signing_key, store_key};
pub use local::{
    ALREADY_RUNNING, Elsewhere, History, LinkState, Machine, Missed, NOT_KNOWN, Outcome,
    PairingCode, Reply, Request, Status, Unread, admit,
};
pub use log::log_to_file;
pub use node::{BROADCAST_MAX, LOGGED, Node, NodeError, RECIPIENTS, is_in_use};
pub use process::{Process, started_by};
pub use sleep::{Clocks, HELD_UP, SLEPT, Sleep};

// Parts of requests and replies.
pub use bark_proto::{
    Address, Broadcast, ContentType, DEPTH_MAX, End, MachineKey, MachineName, Message, MessageId,
    Presence, Refusal, SessionAddress, SessionName, Text,
};
pub use bark_store::{
    Acked, Break, Change, Checked, Load, Notice, Notices, Page, PairingNews, Queue, Reason,
    Renamed, Sent, Step, Track, Waiting,
};

/// Such as `0.1.0 (1a2b3c4)`. Whoever builds bark names the commit in `BARK_COMMIT`, as `make install`
/// does.
pub static VERSION: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| {
    let version = env!("CARGO_PKG_VERSION");
    match option_env!("BARK_COMMIT") {
        None | Some("") => version.into(),
        Some(commit) => format!("{version} ({commit})"),
    }
});
