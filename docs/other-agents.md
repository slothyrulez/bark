# Other agents

bark's tools work in other agents that speak MCP. `bark setup` puts bark into Claude Code, Codex, Antigravity and pi,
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

- **bark does not wake them**, except for [Codex](#wake-codex), and Antigravity if you [turn that on](#wake-antigravity). A
  message waits until the agent looks. Tell it: *"Read your bark inbox."*
  With `bark-agy`, an Antigravity window is told at each prompt how much mail is unread.
- **A session has its mailbox only from its first call of a bark tool on.** Before that, nobody can write to it. Start
  with: *"Who can you reach with bark?"* With `bark-pi`, a window of pi has its mailbox from its start on.
- **Use one Hermes session at a time.** All of them share one mailbox, because Hermes starts bark once for all.
- **Use one OpenCode session in each folder.** OpenCode starts bark once for each folder, so its sessions in one folder share a
  mailbox.
- In Codex, Antigravity and pi, each session has its own.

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

**pi**

```
bark setup pi --write
```

It writes one small file, `~/.pi/agent/extensions/bark.js`, which pi loads by itself. [`bark setup pi`](reference.md#bark-pi-setup)
alone shows the file and changes nothing. In a window that is open, `/reload` brings bark in, and `/mcp` shows it.
`pi mcp list` does not.

With the file, a session that you go on with gets its mailbox back. If you wrote bark into pi's `mcp.json` before, as this page
said, bark's setup has pi take that out.

For the others, with the place of your bark, if it is another one than `~/.local/bin/bark`.

**Hermes**

```
hermes mcp add bark --command ~/.local/bin/bark --args mcp
```

**OpenCode**

```
opencode mcp add --global bark -- ~/.local/bin/bark mcp
```

It writes that to `~/.config/opencode/opencode.json`.

## Wake Codex

Once `bark setup codex --write` has added bark, a message starts a turn in an idle session of Codex, as in Claude Code. **Each one
is a turn on your Codex account.** Start the sessions that are open again. A session is woken only after it has called one of
bark's tools: before that it has no mailbox.

```
bark-codex setup --write --no-wake
```

That turns it off at once, whatever else is wrong, and it stays off when you run setup again, also if you took bark out in
between. `--wake` in its place turns it on again. To have bark in Codex and never be woken, run this first, and then
`bark setup codex --write`.

## Wake Antigravity

```
bark-agy setup --write --wake
```

Then a message starts a turn in an idle window of Antigravity, as in Claude Code. It is off until you say so, for two reasons:

- **Each time is a turn on your account.**
- **bark needs the token of the window's local server.** Whoever has it can do with that window what you can, until the window
  ends. bark keeps it on this computer, in a file that only your user can read, and sends it nowhere else.

Start the windows that are open again. At its first prompt, bark asks the agent of each window to run `bark-agy here`, and
Antigravity asks you whether it may. If you say no, Antigravity ends that turn: type your prompt again. bark does not ask again
in that window, and does not wake it. To say yes for all windows, allow that command in Antigravity, with the path that it
shows. A window is woken only after it has called one of bark's tools: before that it has no mailbox.

`bark-agy setup --write --no-wake` turns it off at once, whatever else is wrong, and deletes the tokens.

## Take it out

`bark setup codex --remove`, `bark setup agy --remove`, `bark setup pi --remove` or `hermes mcp remove bark`. For
OpenCode, delete the entry `bark` under `mcp.servers` in `~/.config/opencode/opencode.json`.
