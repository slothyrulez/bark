//! The agent programs that bark knows.

use bark_node::AgentName;

/// One agent program.
pub struct Agent {
    /// bark's word for it, which is also in the name of the program that knows it: `bark-<word>`.
    pub word: &'static str,
    /// What people call it.
    pub name: &'static str,
    /// The file that starts it, as it is found on the PATH.
    pub program: &'static str,
    /// What it calls itself in the handshake of MCP.
    pub client: &'static str,
    /// The name under which each of its tool calls says, in `_meta`, from which conversation it comes. `None`
    /// for one whose calls do not say that.
    pub thread: Option<&'static str>,
}

/// Only those whose handshake somebody measured, and that have a program that knows them: Claude Code
/// 2.1.358, Codex 0.180.0, Antigravity and pi 1.11.0.
pub const AGENTS: [Agent; 4] = [
    Agent {
        word: "claude",
        name: "Claude Code",
        program: "claude",
        client: "claude-code",
        thread: None,
    },
    Agent {
        word: "codex",
        name: "Codex",
        program: "codex",
        client: "codex-mcp-client",
        thread: Some("threadId"),
    },
    Agent {
        word: "agy",
        name: "Antigravity",
        program: "agy",
        client: "antigravity-client",
        // Its calls may name one, but a window goes on in another conversation after `/new`, and then `bark mcp`
        // would not know which to wake for as long as it runs. The part for Antigravity knows the one of the last
        // turn from its hook.
        thread: None,
    },
    Agent {
        word: "pi",
        name: "pi",
        program: "pi",
        client: "pi",
        thread: None,
    },
];

/// bark's word for the program that calls itself `client` in the handshake of MCP, if that is exactly one
/// of the known ones. What a program says about itself is the text of somebody else: it is compared here
/// and goes nowhere else.
pub fn of_client(client: &str) -> Option<AgentName> {
    let agent = AGENTS.iter().find(|agent| agent.client == client)?;
    agent.word.parse().ok()
}

/// The name under which the tool calls of this agent program say from which conversation they come, if they
/// do. Measured with Codex 0.180.0.
pub fn thread(agent: &AgentName) -> Option<&'static str> {
    let known = AGENTS.iter().find(|known| known.word == agent.as_str())?;
    known.thread
}

/// What people call an agent program. A newer node may know one that this bark has no name for: then it is
/// bark's word itself, which has the form of an [`AgentName`] and so is safe to show.
pub fn name(agent: &AgentName) -> &str {
    let known = AGENTS.iter().find(|known| known.word == agent.as_str());
    known.map_or(agent.as_str(), |known| known.name)
}
