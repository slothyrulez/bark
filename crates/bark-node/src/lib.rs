//! The daemon that owns all state: store, link and local socket.

mod address;
mod asking;
mod config;
mod key;
mod line;
mod log;
mod machines;
mod node;
mod sleep;

pub use address::has_address;
pub use config::{Config, ConfigError};
pub use key::{KeyError, link_secret, signing_key, store_key};
pub use log::log_to_file;
pub use node::{BROADCAST_MAX, LOGGED, Node, NodeError, RECIPIENTS, is_in_use};
pub use sleep::{Clocks, HELD_UP, SLEPT, Sleep};

// A program that talks to the node needs no more than this. Whoever has the node has it too.
pub use bark_client::*;

/// Such as `0.1.0 (1a2b3c4)`. Whoever builds bark names the commit in `BARK_COMMIT`, as `make install`
/// does.
pub static VERSION: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| {
    let version = env!("CARGO_PKG_VERSION");
    match option_env!("BARK_COMMIT") {
        None | Some("") => version.into(),
        Some(commit) => format!("{version} ({commit})"),
    }
});
