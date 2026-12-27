//! Words that the tools and the commands share.

use bark_node::{Reason, Refusal};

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
