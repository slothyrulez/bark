//! What the program that starts `bark mcp` says about its session, in the environment. Claude Code says it in
//! variables of its own. The extension of another agent program, which has the program start bark, says it in some
//! of bark's.
//!
//! None of it proves anything: whoever starts bark can say what they like. It is a hint which mailbox is meant, and
//! the node gives a session only a mailbox that nobody uses, or that of the last process that stood for its
//! conversation.

use std::path::PathBuf;

use bark_node::Process;

use crate::{background, claude};

/// The id of the session, which stays the same when somebody goes on with it. Empty, if the extension cannot tell.
const CONVERSATION: &str = "BARK_CONVERSATION";
/// `true` in a window in which somebody sits.
const WINDOW: &str = "BARK_WINDOW";
/// `true` below a `bark-<agent> session`, which stands for one conversation.
const STANDS_FOR_CONVERSATION: &str = "BARK_STANDS_FOR_CONVERSATION";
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

/// Whether this server is only there for the one conversation that is named.
pub fn stands_for_conversation() -> bool {
    is_named()
        && conversation().is_some()
        && std::env::var_os(STANDS_FOR_CONVERSATION).is_some_and(|word| word == "true")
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
