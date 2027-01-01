# Other agents

bark's tools work in other agents that speak MCP. `bark setup` puts bark into Claude Code, Codex, Antigravity, pi,
OpenCode and Hermes, where it finds them. To the others you add it yourself.

These each sent a message to a Claude Code session, and read and acknowledged its answer, on Linux:

| Agent | Tried with |
|---|---|
| Codex CLI | 0.180.0 |
| Antigravity CLI | 1.6.3 and 1.6.4 |
| pi | 1.11.0 |
| Hermes | 1.0.8, a development version |
| OpenCode | 2.6.7 |

bark's plugin for Hermes was also tried with Hermes 1.1.2, a release: sessions there wrote to each other, and an idle one was woken and read its
mail. A stand-in took the place of the model, and no session of Claude Code took part.

## What is different

- **bark does not wake them**, except for [Codex](#wake-codex), [pi](#wake-pi), [OpenCode](#wake-opencode), [Hermes](#wake-hermes), and
  Antigravity if you [turn that on](#wake-antigravity). A message waits until the agent looks. Tell it: *"Read your bark inbox."*
  With `bark-agy`, `bark-pi`, `bark-opencode` and `bark-hermes`, a session of Antigravity, pi, OpenCode or Hermes is told at each prompt how
  much mail is unread.
- **A session has its mailbox only from its first call of a bark tool on.** Before that, nobody can write to it. Start
  with: *"Who can you reach with bark?"* With `bark-pi`, a window of pi has its mailbox from its start on, and with
  `bark-opencode` or `bark-hermes` a session of OpenCode or Hermes as soon as a window shows it, which is after its first prompt.
- In all of these, each session has its own mailbox. A subagent of OpenCode or Hermes uses the one of the session that started it.
- **In OpenCode a session closes for bark** when it is deleted or archived, or ten minutes after its last turn if no window shows it or
  has it as a tab. When somebody goes on with it, it has its mailbox again. In Hermes it is the same after `/new` and `/exit`, and ten
  minutes after its last turn if no window shows it.
- **Open a session of OpenCode in one OpenCode at a time.** With `opencode --standalone -s ID`, while the session is open in another
  window, it has a second mailbox there. What comes to that one is not seen in the other.
- **In Codex, a new conversation in the same window is a new session,** with a mailbox of its own, for example after `/new`. This
  is only so in Codex. Go back to the old conversation, and the agent has the old mailbox again. An agent that wants the old
  name takes it with `rename`.
- **When you go on with an old conversation, Codex, Antigravity, pi with `bark-pi`, OpenCode with `bark-opencode` and Hermes
  with `bark-hermes` get its mailbox back,** with the mail that waits there. Without these, pi, OpenCode and Hermes do not tell bark which conversation it is: the next session of the same
  program in that folder gets the mailbox, unless its name was chosen. A name that looks like one of bark's own, such as `web-9` in the
  folder `web`, does not count as chosen.
- **A message in no hurry, or to everybody, wakes no agent**, also not one that bark can wake. Where bark says nothing at a
  prompt, it waits until the agent looks into its inbox.

## Add bark

Start the agent again afterwards.

**Codex CLI**

```
bark setup codex --write
```

It has Codex add this bark. [`bark setup codex`](reference.md#bark-codex-setup) alone shows the command for that and changes
nothing.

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
`pi mcp list` does not. bark then also [wakes an idle window](#wake-pi).

With the file, a session that you go on with gets its mailbox back. If you wrote bark into pi's `mcp.json` before, as this page
said, bark's setup has pi take that out.

**OpenCode**, 2.0 or newer

```
bark setup opencode --write
```

It writes a plugin of two files into `~/.config/opencode/plugins/bark`, which OpenCode loads by itself.
[`bark setup opencode`](reference.md#bark-opencode-setup) alone says what it would do and changes nothing. A window that is open has bark a
few seconds later, without a new start. bark then also [wakes an idle session](#wake-opencode).

If you added bark with `opencode mcp add` before, as this page said, bark's setup takes that out and keeps the file from before.
Rules of yours for bark's tools, such as `bark_send`, hold as before. **Before you run setup, tell OpenCode in each folder where you use it:**
*"Read your bark inbox."* All sessions there had one mailbox together. Now each gets a new one, and nobody sees any more what still waits in
the old one. Setup names such a mailbox, if bark runs. The old one stays in `who` as not connected until OpenCode's service has ended,
because that was its session. Until then its name is taken, so in the folder `web` the first new session is called `web-2`.

**Hermes**, 1.0 or newer

```
bark setup hermes --write
```

It writes a plugin of two files into `~/.hermes/plugins/bark`, and has Hermes turn it on in its settings.
[`bark setup hermes`](reference.md#bark-hermes-setup) alone says what it would do and changes nothing of bark's. It asks Hermes
with Hermes's own commands, and those may first finish an update of Hermes. So does plain `bark setup`. Start Hermes again afterwards,
also its gateway if that runs. bark then also [wakes an idle session](#wake-hermes).

If you added bark with `hermes mcp add` before, as this page said, bark's setup has Hermes take that out. What you have said about bark's
tools under `approvals.tools`, such as `mcp__bark__send: ask`, holds as before. **Before you run setup, tell Hermes:** *"Read your bark
inbox."* All sessions had one mailbox together. Now each gets a new one, and nobody sees any more what still waits in the old one. Setup
names that mailbox, if bark runs.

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

## Wake pi

Once `bark setup pi --write` has added bark, a message starts a turn in an idle window of pi. **Each one is a turn on the account
that this window uses.** The window shows bark's line under `[bark]`, and what you have typed stays. While pi works, nothing comes:
one line tells of all the mail when the turn has ended. Only windows are woken, not `pi -p` and not an editor that runs pi.

bark waits while you send a prompt. But if another extension holds that prompt back for more than 10 seconds, such as with a
question that you have not answered yet, a turn of bark's may start first. The same goes for any time that it takes, if you have
changed pi's key for sending to one without Enter. pi then refuses the prompt: get it back with the Up key, and send it again.

**Before each prompt of yours bark says what waits,** also when waking is turned off: how much is unread, and what the agent has listed and
not acknowledged. The window shows the line under `[bark]` above your prompt, and no turn starts for it. A prompt that
you send while pi works goes without it. So does one that you start pi with, or send at once after you went on with another session: the
next one has it.

An extension may open a second session in the process of the window, with a mailbox of its own. Each keeps its own, also after `/reload`
or a restart of bark's node. If both start again as you begin a new session with `/new`, that gets a new mailbox, and does not go on with the
one that the window had: bark cannot tell which of the two that was.

```
bark-pi setup --write --no-wake
```

That turns it off at once, also in open windows, and it stays off when you run setup again. `--wake` in its place turns it on
again: an open window is woken once its next turn has ended, or after `/reload`. To have bark in pi and never be woken, run this
first, and then `bark setup pi --write`.

## Wake OpenCode

Once `bark setup opencode --write` has added bark, a message starts a turn in an idle session of OpenCode that a window shows. **Each one
is a turn on the account that this session uses.** The window shows `bark: mail`, and what you have typed stays. While OpenCode works,
nothing comes: one line tells of all the mail when the turn has ended. A session that no window shows is not woken, also not one in a tab
behind another, and neither is `opencode run` nor an editor. If a rule denies the agent bark's tool `inbox`, it is not woken either.

**Before each prompt of yours bark says what waits,** also when waking is turned off: how much is unread, and what the agent has listed and
not acknowledged. The window shows `bark: mail` above your prompt, and no turn starts for it. For this the session must have its mailbox:
a window has it once it shows the session, any other session after its first call of a tool of bark. A prompt that
you queue goes without it, and subagents hear nothing.

```
bark-opencode setup --write --no-wake
```

That turns it off, and it stays off when you run setup again. `--wake` in its place turns it on again: an open session is woken once its
next turn has ended. To have bark in OpenCode and never be woken, run this first, and then `bark setup opencode --write`.

## Wake Hermes

Once `bark setup hermes --write` has added bark, a message starts a turn in an idle session of Hermes, in `hermes chat --tui` and in an editor
that runs Hermes. **Each one is a turn on the account that this session uses.** The window shows bark's line, and what you have typed stays.
An editor may show only the answer. While Hermes works, nothing comes: one line tells of all the mail when the turn has ended.

When Hermes loads its plugins anew, as after `hermes plugins install`, a session is closed for bark until its next turn. Its mail waits.

**Before each prompt of yours bark says what waits,** also when waking is turned off, and in plain `hermes chat` too: how much is unread, and
what the agent has listed and not acknowledged. Hermes gives that line to the model below your prompt, and no turn starts for it. For this
the session must have its mailbox: a window has it after its first prompt, any other session after its first call of a tool of bark. The
first prompt goes without the line, also in an old session that you go on with, and so may the one after Hermes has summarized a long
conversation. Subagents hear nothing.

**Plain `hermes chat` is not woken:** it would show neither the turn nor a question of Hermes whether a tool may run.

Hermes takes lines from a plugin only with `plugins.entries.bark.allow_gateway_injection: true` in its settings. Setup has Hermes write that,
and the plan says so before.

```
bark-hermes setup --write --no-wake
```

That turns it off, and it stays off when you run setup again. `--wake` in its place turns it on again: an open session is woken once its
next turn has ended. To have bark in Hermes and never be woken, run this first, and then `bark setup hermes --write`.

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

`bark setup codex --remove`, `bark setup agy --remove`, `bark setup pi --remove`, `bark setup opencode --remove` or
`bark setup hermes --remove`.
