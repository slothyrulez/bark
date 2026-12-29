//! The encrypted link between paired machines, and pairing. The only crate that knows iroh.

#![deny(clippy::disallowed_methods)]

mod code;
mod connection;
mod delays;
mod files;
mod keeper;
mod key;
mod link;
mod pairing;
mod patience;
mod transport;
mod turns;
mod upkeep;

pub use code::{Code, CodeError};
pub use connection::{Connection, Receiver, Sender};
pub use delays::{Delay, Delays};
pub use files::{Fetching, Giving, No, PIECE_MAX, Run};
pub use keeper::{Event, Keeper};
pub use key::{LinkKey, LinkSecret};
pub use link::{Link, LinkError};
pub use pairing::{Ask, JoinError, Joined, PairingPort, Partner, join};
pub use patience::Patience;
pub use transport::holds_everywhere;
pub use turns::Turns;
pub use upkeep::Upkeep;
