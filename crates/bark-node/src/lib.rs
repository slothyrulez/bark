//! The daemon that owns all state: store, link and local socket.

#![deny(clippy::disallowed_methods)]

mod address;
mod asking;
mod closing;
mod config;
mod fetches;
mod files;
mod gives;
mod key;
mod line;
mod log;
mod machines;
mod node;
mod sleep;

pub use address::has_address;
pub use bark_files::{FileName, FolderId, Limits as FileLimits, place_of};
pub use config::{Config, ConfigError};
pub use key::{KeyError, link_secret, signing_key, store_key};
pub use log::log_to_file;
pub use node::{ACKED_MAX, BROADCAST_MAX, LOGGED, Node, NodeError, RECIPIENTS, is_in_use};
pub use sleep::{Clocks, HELD_UP, SLEPT, Sleep};

// A program that talks to the node needs no more than this. Whoever has the node has it too.
pub use bark_client::*;
