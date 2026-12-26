# Other agents

bark's tools work in other agents that speak MCP. `bark setup` puts bark into Claude Code, Codex and Antigravity,
where it finds them. To the others you add it yourself.

These each sent a message to a Claude Code session, and read and acknowledged its answer, on Linux:

| Agent | Tried with |
|---|---|
| Codex CLI | 0.180.0 |
| Antigravity CLI | 1.6.3 and 1.6.4 |
| pi | 1.11.0 |
| Hermes | 1.0.8, a development version |
| OpenCode | 2.6.7 |

## What is different

- **bark does not wake them.** A message waits until the agent looks. Tell it: *"Read your bark inbox."*
  With `bark-agy`, an Antigravity window is told at each prompt how much mail is unread.
- **A session has its mailbox only from its first call of a bark tool on.** Before that, nobody can write to it. Start
  with: *"Who can you reach with bark?"*
- **Use one Hermes session at a time.** All of them share one mailbox, because Hermes starts bark once for all.
- **Use one OpenCode session in each folder.** OpenCode starts bark once for each folder, so its sessions in one folder share a
  mailbox.
- In Codex, Antigravity and pi, each session has its own.
- **In Codex, a new conversation in the same window is a new session,** with a mailbox of its own, for example after `/new`. This
  is only so in Codex. Go back to the old conversation, and the agent has the old mailbox again. An agent that wants the old
  name takes it with `rename`.
- **When you go on with an old conversation, Codex and Antigravity get its mailbox back,** with the mail that waits there. pi,
  Hermes and OpenCode do not tell bark which conversation it is, and bark cannot tell these three apart: the next session of any
  of them in the same folder gets the mailbox, unless its name was chosen. A name that looks like one of bark's own, such as
  `web-9` in the folder `web`, does not count as chosen. Another window of pi keeps its own one while it is open.

## Add bark

Start the agent again afterwards.

**Codex CLI**

```
bark setup codex --write
```

It has Codex add this bark. [`bark setup codex`](reference.md#bark-codex-setup) alone shows the command for that and changes
nothing.

Codex starts bark without `XDG_RUNTIME_DIR`. bark 0.2.0 does not start then, and Codex does not say so. Later versions do not
need the variable. With 0.2.0, pass it on in `~/.codex/config.toml`:

```toml
[mcp_servers.bark]
command = "/home/you/.local/bin/bark"
args = ["mcp"]
env_vars = ["XDG_RUNTIME_DIR"]
```

**Antigravity CLI**

```
bark setup agy --write
```

It has Antigravity add the bark that lies next to it, and adds a hook that says at each prompt how much mail is unread.
[`bark setup agy`](reference.md#bark-agy-setup) alone shows both and changes nothing.

For the others, with the place of your bark, if it is another one than `~/.local/bin/bark`.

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

**OpenCode**

```
opencode mcp add --global bark -- ~/.local/bin/bark mcp
```

It writes that to `~/.config/opencode/opencode.json`.

## Take it out

`bark setup codex --remove`, `bark setup agy --remove` or `hermes mcp remove bark`. For pi, delete the entry in its file. For
OpenCode, delete the entry `bark` under `mcp.servers` in `~/.config/opencode/opencode.json`.
