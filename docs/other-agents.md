# Other agents

bark's tools work in other agents that speak MCP. `bark setup` serves only Claude Code, so you add bark to them yourself.

These each sent a message to a Claude Code session, and read and acknowledged its answer, on Linux:

| Agent | Tried with |
|---|---|
| Codex CLI | 0.180.0 |
| Antigravity CLI | 1.6.3 |
| pi | 1.11.0 |
| Hermes | 1.0.8, a development version |

## What is different

- **bark does not wake them.** A message waits until the agent looks. Tell it: *"Read your bark inbox."*
- **A session has its mailbox only from its first call of a bark tool on.** Before that, nobody can write to it. Start
  with: *"Who can you reach with bark?"*
- **One session at a time of Codex, and one of Hermes.** Their sessions share one parent process, and bark tells sessions
  apart by that. Two at once would share a mailbox.

## Add bark

With the place of your bark, if it is another one than `~/.local/bin/bark`. Start the agent again afterwards.

**Codex CLI**

```
codex mcp add bark -- ~/.local/bin/bark mcp
```

Codex starts bark without `XDG_RUNTIME_DIR`. bark 0.2.0 then finds no node. Newer versions find its folder themselves. With
0.2.0, pass the variable on in `~/.codex/config.toml`:

```toml
[mcp_servers.bark]
command = "/home/you/.local/bin/bark"
args = ["mcp"]
env_vars = ["XDG_RUNTIME_DIR"]
```

**Antigravity CLI**

```
agy mcp add bark ~/.local/bin/bark mcp
```

**pi**

In `~/.pi/agent/mcp.json`, with the full path:

```json
{
  "mcpServers": {
    "bark": {
      "command": "/home/you/.local/bin/bark",
      "args": ["mcp"]
    }
  }
}
```

`pi mcp list` shows whether pi read it.

**Hermes**

```
hermes mcp add bark --command ~/.local/bin/bark --args mcp
```

## Take it out

Remove the entry for `bark` again, with the agent's own command or in its file.
