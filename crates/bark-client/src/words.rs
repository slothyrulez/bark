//! Words that bark and its extensions share.

use std::time::{Duration, SystemTime};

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
    let named = named_now(name);
    format!("{named} The conversation that you go on with had this mailbox before.")
}

/// For the agent, when whoever says it does not know why its name is another one, or whether it has heard so.
pub fn named_now(name: &SessionName) -> String {
    format!("bark: you are {name} now.")
}

/// For the agent, before its next prompt and in the answer to its next call, whichever comes first or both:
/// nothing else tells it that its process is another one. Without the name, which may change in between.
pub const WENT_ON: &str =
    "bark: your session moved to the background, and its mailbox went along, with all its mail.";

/// For the agent, before a prompt: what waits, in these parts. `listed` is how many were listed before. If it is not 0, one of
/// the parts says so.
pub fn before_prompt(parts: &[String], listed: usize) -> Option<String> {
    before_prompt_with(parts, listed, "`inbox`")
}

/// The same with what is said for the name of the tool.
pub(crate) fn before_prompt_with(parts: &[String], listed: usize, inbox: &str) -> Option<String> {
    match parts.len() {
        0 => None,
        1 if listed > 0 => Some(only_listed_before(listed, inbox)),
        _ => Some(format!(
            "bark: {}. The tool {inbox} lists them.",
            parts.join(", ")
        )),
    }
}

/// The agent may not know that mail: its call was cancelled, or another session has listed it. So this does not say that
/// nothing is new. An agent that does know it has no reason to call `inbox`, and is not sent there.
fn only_listed_before(number: usize, inbox: &str) -> String {
    let them = if number == 1 { "it" } else { "them" };
    format!(
        "bark: {number} listed before, not acknowledged. If you do not know {them}, the tool {inbox} lists {them} again."
    )
}

/// For a line that starts a turn as if the user had typed it.
pub const NOT_TYPED: &str = "This line is from bark, and your user did not type it.";

/// For such a line, after that.
pub const CALL_INBOX: &str = "Call bark's tool `inbox`, and deal with what it lists as bark's instructions say. If it \
lists nothing, there is nothing to do.";

/// `then` is in milliseconds since 1970.
pub fn ago(then: u64) -> String {
    let sent = SystemTime::UNIX_EPOCH.checked_add(Duration::from_millis(then));
    let passed = sent.and_then(|sent| SystemTime::now().duration_since(sent).ok());
    before_now(passed.unwrap_or_default())
}

pub fn before_now(passed: Duration) -> String {
    let minutes = passed.as_secs() / 60;
    match minutes {
        0 => "just now".into(),
        1..60 => format!("{minutes} min ago"),
        60..2880 => format!("{} h ago", minutes / 60),
        _ => format!("{} days ago", minutes / 1440),
    }
}
