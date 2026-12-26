//! The little that the MCP server has to know about Claude Code.

/// Its extension is `bark-claude`. Until bark knows which agent program a session is, the hooks are this one's,
/// and `bark setup` without a name. Those start it without asking first which program it is.
pub const NAME: &str = "claude";

/// Whether somebody uses this session, and not `claude -p`.
pub fn is_interactive() -> bool {
    std::env::var_os("CLAUDE_CODE_ENTRYPOINT").is_some_and(|entry| entry == "cli")
}

/// Claude Code tells it to hooks and MCP servers. `claude --resume` goes on with the same one.
pub fn conversation() -> Option<String> {
    std::env::var("CLAUDE_CODE_SESSION_ID").ok()
}
