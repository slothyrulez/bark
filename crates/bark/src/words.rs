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
            Refusal::OneAtATime => "the files of another message are on their way there",
            Refusal::NoRoom => "that machine has no room for its files now, or cannot write them",
            Refusal::FilesTooLarge => "its files are more than that machine takes",
            Refusal::FilesChanged => "its files were changed before that machine had them all",
            Refusal::BadFiles => {
                "that machine does not take the names of its files, or what came was not what was sent"
            }
        },
        None => "for a reason that is not known",
    }
}
