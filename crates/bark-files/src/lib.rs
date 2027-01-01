//! Files that a message takes along. What of a session's folder may be sent, and whether the names and sizes
//! that another machine offers may be taken. It knows no node and no network, and it blocks while it reads.
//!
//! A file's name is as private as a message's text: no error and no `Debug` here says one. Whoever has to
//! tell an agent which file it was asks for it with [`Refusal::at`].

#![deny(clippy::disallowed_methods)]

mod fetch;
mod folder;
mod name;
mod offer;
mod pieces;
mod received;
mod refusal;

pub use fetch::{Fetch, Next, Run};
pub use folder::{Folder, FolderId, Found, Listed, Rules, Seen, Walked};
pub use name::{DEPTH_MAX, FILE_NAME_MAX, FileName, FileNameError, PART_MAX};
pub use offer::{Limits, check};
pub use pieces::{Given, Known, PIECE, PIECE_MAX, length};
pub use received::{Half, Received, Taking, Whole, place_of};
pub use refusal::{Fault, Refusal};
