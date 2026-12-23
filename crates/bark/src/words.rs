//! Words that the tools and the commands share.

use std::time::{Duration, SystemTime};

use bark_node::{ClientError, Reason, Refusal, Reply};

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

pub fn refused(reason: Option<Reason>) -> &'static str {
    match reason {
        Some(Reason::Unpaired) => "the pairing with its machine was ended here",
        Some(Reason::Refused(refusal)) => match refusal {
            Refusal::UnknownRecipient => "no session has this name",
            Refusal::TooLarge => "the message is too long for it",
            Refusal::MailboxFull => "its mailbox is full",
            Refusal::BadSignature => "the signature is wrong",
            Refusal::TooDeep => "it passes on a chain of forwards deeper than that machine takes",
            Refusal::NotTheirs => {
                "it passes on a message that was not written to the machine that passed it on"
            }
        },
        None => "for a reason that is not known",
    }
}

/// `then` is in milliseconds since 1970.
pub fn ago(then: u64) -> String {
    let sent = SystemTime::UNIX_EPOCH.checked_add(Duration::from_millis(then));
    let passed = sent.and_then(|sent| SystemTime::now().duration_since(sent).ok());
    let minutes = passed.unwrap_or_default().as_secs() / 60;
    match minutes {
        0 => "just now".into(),
        1..60 => format!("{minutes} min ago"),
        60..2880 => format!("{} h ago", minutes / 60),
        _ => format!("{} days ago", minutes / 1440),
    }
}
