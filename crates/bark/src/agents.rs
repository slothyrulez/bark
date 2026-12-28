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
    pub conversation: Option<&'static str>,
    /// Whether one process of it serves several sessions, each with an MCP server of its own. Then the parent of
    /// that server is no session.
    pub shares_parent: bool,
    /// Whether its hooks wake a session, or something that waits as they do. Then of its extension only counts when it
    /// says that its user turned that off, or that none of them waits in this session.
    pub hooks: bool,
    /// Whether it asks its user before a session reads what other agents sent, unless a rule says otherwise. Then its extension
    /// knows that rule, and says how it stands.
    pub asks_to_read: bool,
}

/// Only those whose handshake somebody measured, and that have a program that knows them: Claude Code
/// 2.1.358, Codex 0.180.0, Antigravity, pi 1.11.0, OpenCode 2.6.7 and Hermes 1.0.8.
pub const AGENTS: [Agent; 6] = [
    Agent {
        word: "claude",
        name: "Claude Code",
        program: "claude",
        client: "claude-code",
        conversation: None,
        shares_parent: false,
        hooks: true,
        asks_to_read: true,
    },
    Agent {
        word: "codex",
        name: "Codex",
        program: "codex",
        client: "codex-mcp-client",
        conversation: Some("threadId"),
        shares_parent: true,
        hooks: false,
        asks_to_read: false,
    },
    Agent {
        word: "agy",
        name: "Antigravity",
        program: "agy",
        client: "antigravity-client",
        // The one that the user started. An agent may start others for a part of its work.
        conversation: Some("antigravity.google/root_conversation_id"),
        shares_parent: false,
        hooks: false,
        asks_to_read: true,
    },
    Agent {
        word: "pi",
        name: "pi",
        program: "pi",
        client: "pi",
        // Its extension starts a server for each session, and tells it.
        conversation: None,
        shares_parent: false,
        hooks: true,
        asks_to_read: false,
    },
    Agent {
        word: "opencode",
        name: "OpenCode",
        program: "opencode",
        // Also of the server that somebody added by hand, which serves all sessions of a folder.
        client: "opencode",
        // As with pi.
        conversation: None,
        shares_parent: false,
        hooks: true,
        asks_to_read: false,
    },
    Agent {
        word: "hermes",
        name: "Hermes",
        program: "hermes",
        // Also of the server that somebody added by hand, which serves all sessions.
        client: "hermes-agent",
        // As with pi.
        conversation: None,
        shares_parent: false,
        hooks: true,
        asks_to_read: false,
    },
];

/// bark's word for the program that calls itself `client` in the handshake of MCP, if that is exactly one
/// of the known ones. What a program says about itself is the text of somebody else: it is compared here
/// and goes nowhere else.
pub fn of_client(client: &str) -> Option<AgentName> {
    let agent = AGENTS.iter().find(|agent| agent.client == client)?;
    agent.word.parse().ok()
}

fn known(agent: &AgentName) -> Option<&'static Agent> {
    AGENTS.iter().find(|known| known.word == agent.as_str())
}

/// The name under which its tool calls say from which conversation they come, if they do.
pub fn conversation(agent: &AgentName) -> Option<&'static str> {
    known(agent)?.conversation
}

/// The same, only for one that starts a server for each conversation: there, the conversation says which session
/// it is. Another one keeps its server when it goes on with another conversation.
pub fn thread(agent: &AgentName) -> Option<&'static str> {
    let its = known(agent).filter(|known| known.shares_parent)?;
    its.conversation
}

/// Whether its hook says too in which conversation the session is. Only one that keeps its server when it goes on with
/// another conversation needs that.
pub fn hook_names(agent: &AgentName) -> bool {
    known(agent).is_some_and(|known| known.conversation.is_some() && !known.shares_parent)
}

/// Whether the parent of its MCP server serves other sessions too.
pub fn shares_parent(agent: &AgentName) -> bool {
    known(agent).is_some_and(|known| known.shares_parent)
}

/// Whether the hooks of this agent program wake its sessions, or something that waits as they do.
pub fn hooks(agent: &AgentName) -> bool {
    known(agent).is_some_and(|known| known.hooks)
}

/// What people call an agent program. A newer node may know one that this bark has no name for: then it is
/// bark's word itself, which has the form of an [`AgentName`] and so is safe to show.
pub fn name(agent: &AgentName) -> &str {
    known(agent).map_or(agent.as_str(), |known| known.name)
}
