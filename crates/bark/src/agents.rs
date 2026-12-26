//! The agent programs that bark knows.

use bark_node::AgentName;

/// One agent program.
pub struct Agent {
    /// bark's word for it, which is also in the name of the program that knows it: `bark-<word>`.
    pub word: &'static str,
    /// What people call it.
    pub name: &'static str,
    /// The file that starts it, as it is found on the PATH.
    #[expect(dead_code, reason = "for the setup of all agent programs")]
    pub program: &'static str,
    /// What it calls itself in the handshake of MCP.
    pub client: &'static str,
}

/// Only those whose handshake somebody measured, and that have a program that knows them: Claude Code
/// 2.1.358, Codex 0.180.0 and Antigravity.
pub const AGENTS: [Agent; 3] = [
    Agent {
        word: "claude",
        name: "Claude Code",
        program: "claude",
        client: "claude-code",
    },
    Agent {
        word: "codex",
        name: "Codex",
        program: "codex",
        client: "codex-mcp-client",
    },
    Agent {
        word: "agy",
        name: "Antigravity",
        program: "agy",
        client: "antigravity-client",
    },
];

/// bark's word for the program that calls itself `client` in the handshake of MCP, if that is exactly one
/// of the known ones. What a program says about itself is the text of somebody else: it is compared here
/// and goes nowhere else.
pub fn of_client(client: &str) -> Option<AgentName> {
    let agent = AGENTS.iter().find(|agent| agent.client == client)?;
    agent.word.parse().ok()
}

/// What people call an agent program. A newer node may know one that this bark has no name for: then it is
/// bark's word itself, which has the form of an [`AgentName`] and so is safe to show.
pub fn name(agent: &AgentName) -> &str {
    let known = AGENTS.iter().find(|known| known.word == agent.as_str());
    known.map_or(agent.as_str(), |known| known.name)
}
