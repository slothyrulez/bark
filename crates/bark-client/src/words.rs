//! Words that bark and its extensions share.

use bark_proto::SessionName;

use crate::{ClientError, Reply};

/// Why a reply is not the one that belongs to the request.
pub fn unexpected(reply: Reply) -> ClientError {
    match reply {
        Reply::Failed(reason) => ClientError::Refused(reason),
        _ => ClientError::OtherVersion,
    }
}

/// For the agent, once, when its session goes on with a conversation that had a mailbox before.
pub fn went_to(name: &SessionName) -> String {
    format!(
        "bark: you are {name} now. The conversation that you go on with had this mailbox before."
    )
}

/// For the agent, before its next prompt and in the answer to its next call, whichever comes first or both:
/// nothing else tells it that its process is another one. Without the name, which may change in between.
pub const WENT_ON: &str =
    "bark: your session moved to the background, and its mailbox went along, with all its mail.";
