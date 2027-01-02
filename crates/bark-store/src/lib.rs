//! The encrypted database and the delivery state machine. The only crate that knows Turso.

#![deny(clippy::disallowed_methods)]

mod closing;
mod compare;
mod files;
mod here;
mod history;
mod key;
mod machines;
mod mailbox;
mod names;
mod outbox;
mod store;
mod tracks;
mod values;

pub use closing::Anew;
pub use files::{FilesFrom, Kept, ToGive};
pub use here::{Done, Here};
pub use history::Entry;
pub use key::StoreKey;
pub use machines::{INVITED, Paired, Pairing, Partner};
pub use mailbox::{Held, Limits, Part, Receipt, Received, Sender, Told, Unread};
pub use names::{Comer, title_name};
pub use outbox::Offer;
pub use store::{Store, StoreError};
pub use tracks::Unended;

// What it answers with, and the node passes on.
pub use bark_proto::{
    Acked, Break, Change, Checked, Load, Notice, Notices, Origin, Page, PairingNews, Queue, Reason,
    Renamed, Sent, Share, Step, Track, Waiting, Why,
};
