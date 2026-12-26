//! Words that bark and its extensions share.

use crate::{ClientError, Reply};

/// Why a reply is not the one that belongs to the request.
pub fn unexpected(reply: Reply) -> ClientError {
    match reply {
        Reply::Failed(reason) => ClientError::Refused(reason),
        _ => ClientError::OtherVersion,
    }
}

/// For the agent, before its next prompt and in the answer to its next call, whichever comes first or both:
/// nothing else tells it that its process is another one. Without the name, which may change in between.
pub const WENT_ON: &str =
    "bark: your session moved to the background, and its mailbox went along, with all its mail.";

/// For a line that starts a turn as if the user had typed it, after the words that say it is not so.
pub const CALL_INBOX: &str = "Call bark's tool `inbox`, and deal with what it lists as bark's instructions say. If it \
lists nothing, there is nothing to do.";
