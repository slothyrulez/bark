//! What started `bark mcp`, and what that says about its session, in the environment. Claude Code says it in
//! variables of its own. The extension of another agent program, which has the program start bark, says it in some
//! of bark's.
//!
//! None of it proves anything: whoever starts bark can say what they like. It is a hint which mailbox is meant, and
//! the node gives a session only a mailbox that nobody uses, or that of the last process that stood for its
//! conversation.

use std::path::PathBuf;

use bark_node::{Process, Starters};

use crate::{background, claude};

/// The id of the session, which stays the same when somebody goes on with it. Empty, if the extension cannot tell.
const CONVERSATION: &str = "BARK_CONVERSATION";
/// `true` in a window in which somebody sits.
const WINDOW: &str = "BARK_WINDOW";
/// What started the `bark-<agent> session` above this, which is there for one conversation.
const SESSION_STARTER: &str = "BARK_SESSION_STARTER";
/// `false` for a session that its extension will not wake.
const WAKES: &str = "BARK_WAKES";

/// Whether an extension says which session this is. Then nothing of Claude Code counts: an agent program that was
/// started in a terminal of Claude Code has all its variables, and hands them on.
fn is_named() -> bool {
    std::env::var_os(CONVERSATION).is_some()
}

/// The id of the session, if it has one.
pub fn conversation() -> Option<String> {
    if is_named() {
        let id = std::env::var(CONVERSATION).ok();
        return id.filter(|id| !id.is_empty());
    }
    claude::conversation()
}

/// Whether an extension had this server started for this conversation, and for no other.
pub fn is_only_for(its: Option<&str>) -> bool {
    is_named() && its.is_some() && its == conversation().as_deref()
}

/// What is above this server. To ask at once: any of it may end.
pub fn starters() -> Option<Starters> {
    let [server, of_server] = Process::this_and_its_starter()?;
    Some(Starters {
        server,
        of_server,
        of_session: of_session(),
    })
}

fn of_session() -> Option<Process> {
    let is_for_one = is_only_for(conversation().as_deref());
    let its = std::env::var(SESSION_STARTER).ok().filter(|_| is_for_one)?;
    serde_json::from_str(&its).ok()
}

/// Whether somebody uses this session, and not a script.
pub fn is_interactive() -> bool {
    if is_named() {
        return std::env::var_os(WINDOW).is_some_and(|word| word == "true");
    }
    claude::is_interactive()
}

/// Whether its extension has said that nothing wakes this session, before anybody asks it.
pub fn is_never_woken() -> bool {
    is_named() && std::env::var_os(WAKES).is_some_and(|word| word == "false")
}

/// Whether the variables are those of a session of Claude Code that no hook wakes, as in an editor. Another agent program
/// that was started in one has them too.
pub fn is_claude_outside_a_terminal() -> bool {
    !is_named() && claude::is_outside_a_terminal()
}

/// Where the session works.
pub fn folder() -> std::io::Result<PathBuf> {
    let project = std::env::var_os("CLAUDE_PROJECT_DIR").filter(|_| !is_named());
    project.map_or_else(std::env::current_dir, |folder| Ok(folder.into()))
}

/// See `background`: only sessions of Claude Code move there.
pub fn window() -> Option<Process> {
    (!is_named()).then(background::window).flatten()
}

pub fn moved_to() -> Option<String> {
    (!is_named()).then(background::moved_to).flatten()
}
