//! The little that the MCP server has to know about Claude Code.

/// Its extension is `bark-claude`, which comes with every bark. The hooks are this one's, and start it without
/// asking first which program it is.
pub const NAME: &str = "claude";

/// Whether somebody uses this session, and not `claude -p`.
pub fn is_interactive() -> bool {
    std::env::var_os("CLAUDE_CODE_ENTRYPOINT").is_some_and(|entry| entry == "cli")
}

/// Whether it says that it runs in another way, such as in an editor, where no hook waits for mail. Only a hint of what
/// `bark-claude` is asked: that one decides.
pub fn is_outside_a_terminal() -> bool {
    let entry = std::env::var_os("CLAUDE_CODE_ENTRYPOINT").unwrap_or_default();
    !entry.is_empty() && entry != "cli" && entry != "sdk-cli"
}

/// Claude Code tells it to hooks and MCP servers. `claude --resume` goes on with the same one.
pub fn conversation() -> Option<String> {
    std::env::var("CLAUDE_CODE_SESSION_ID").ok()
}
