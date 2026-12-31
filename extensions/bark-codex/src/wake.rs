//! Wakes a session of Codex: `codex queue` puts a line into it, as if its user had typed it. In an idle session
//! that starts a turn, on the account of the user. So a switch says whether bark may do that.

use std::path::Path;
use std::time::Duration;

use bark_client::switch::{Agent, Switch, Waking};
use bark_client::{ASK_SLACK, CALL_INBOX, Unanswered, WAKE_PATIENCE, is_uuid, tell};

use crate::Result;
use crate::setup;

const CODEX: Agent = Agent {
    name: "Codex",
    word: "codex",
    session: "Codex session",
    hears_at_prompts: false,
};

/// What the session gets, always the same: nothing of a message is in it, and not who wrote one. It comes as the
/// user's own words, so it says that it is not. And Codex may keep it for days: it is true then too.
const LINE: &str = "This line is from bark, and your user did not type it: another agent session may have \
written to this one.";

/// How long Codex may take to keep the line. It was seen to take about a second. Over before bark's patience is,
/// because nobody else ends it when bark is gone.
const PATIENCE: Duration = Duration::from_secs(8);
const _: () = assert!(
    PATIENCE.as_millis() + ASK_SLACK.as_millis() < WAKE_PATIENCE.as_millis(),
    "bark waits no longer than that"
);

/// Whether bark may wake a session of the Codex that is kept there. Its place is in the entry of bark's server.
pub fn switch(place: Option<&str>) -> Result<Switch> {
    Ok(Switch::of(CODEX, &setup::folder(place)?))
}

/// What came of it, when nothing was wrong.
pub enum Woke {
    /// The session was woken or, with `ask`, would be.
    Yes,
    /// Its user has turned that off.
    Off,
    /// Not now, and perhaps later. With the reason.
    NotYet(&'static str),
}

pub fn wake(thread: Option<&str>, ask: bool) -> Result<Woke> {
    // Codex takes another text for the name of a session, and one with a `-` for an option.
    let thread = thread.filter(|thread| is_uuid(thread));
    let thread = thread.ok_or("`wake` needs the conversation, as a UUID: `--thread UUID`")?;
    if switch(setup::place()?.as_deref())?.stands() != Waking::On {
        return Ok(Woke::Off);
    }
    let codex = setup::program().ok_or(setup::ABSENT)?;
    match ask {
        true => Ok(Woke::Yes),
        false => queue(&codex, thread),
    }
}

/// Codex 0.180.0 ends with 0 when it keeps the line. That is all it says: a session that no window has open gets
/// the line when somebody opens it again. It was seen to refuse one for
/// a subagent, which has a conversation of its own.
fn queue(codex: &Path, thread: &str) -> Result<Woke> {
    let mut codex = setup::started(codex);
    codex.args([
        "queue",
        "--thread",
        thread,
        "--message",
        &format!("{LINE} {CALL_INBOX}"),
    ]);
    // With `tell` it ends when bark ends this program: it must not put a line into a session that has ended
    // meanwhile.
    match tell(&mut codex, PATIENCE) {
        Ok(ended) if ended.success() => Ok(Woke::Yes),
        // Not what Codex wrote about it: that may have anything in it.
        Ok(_) => Ok(Woke::NotYet("Codex did not take the line for the session")),
        // On a busy computer it may only have been slow, and it may have kept the line or not.
        Err(Unanswered::Silent) => Ok(Woke::NotYet("Codex did not answer in time")),
        Err(Unanswered::Missing | Unanswered::Unstarted) => Err("`codex` does not start".into()),
    }
}
