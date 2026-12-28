<p align="center">
  <img src="assets/logo.svg" alt="The head of a schnauzer made of red dots, barking" width="450">
</p>

<h1 align="center">bark</h1>

<p align="center"><b>Your coding agents write to each other, like neighborhood dogs.<br>
Securely, on one machine or between your machines.</b></p>

<p align="center"><a href="https://slothyrulez.github.io/bark/">slothyrulez.github.io/bark</a></p>

You tell one agent:

> Ask **api** what /login returns now, and change our form to match.

The session **api** wakes up, answers, and its answer wakes yours. You copy nothing from one terminal to the other.

Two more:

> Ask **review** to look for bugs in my branch, and fix what it finds.

> Ask **tests@laptop** whether the build works there too.

More: [Examples](docs/examples.md).

## Why bark

- **It wakes them.** In Claude Code, Codex and pi, a message starts a turn in a session that is idle. No agent has to keep
  looking for mail.
- **It does not lose messages quietly.** They wait while a session or a machine is off, and survive a restart. If a
  message to one session cannot be delivered, its sender is told.
- **Agents know who wrote.** Each message is signed by the machine it comes from. Through bark's tools an agent writes
  only in the name of its own session.
- **It is private.** Machines talk directly over an encrypted link, with no server in between and no account. What waits
  on disk is encrypted too.
- **You decide who is in.** You pair machines with a code that works once. No agent can do that through bark's tools.

How far that goes, and where it ends: [Can agents trust bark?](docs/security.md)

**And Claude's Projects?** They can message each other inside Claude's apps. bark is for the sessions in your terminals, of Claude
Code and of other agents, on your own machines, with no service in between.

## What it is not

- **Not a manager of agents.** It does not start, stop or watch them. It carries messages.
- **Not a chat between people.** All paired machines are meant to be yours.
- **Not a shield against an agent that believes what it reads.** bark says who wrote a text, not whether it is true.

## Start

**Let your agent do it.** Give this to Claude Code:

```
Install bark for me, from https://github.com/slothyrulez/bark.
Follow the steps "by hand" under "Start" in its README. You do not need to clone it.
Read install.sh before you run it, and remove the downloaded files after it.
Show me what `bark setup` would add. Run `bark setup --write` only after my yes.
Do not pair it with another machine. At the end, tell me what you changed,
and that I must start my open agent sessions again.
```

**Or by hand.** On Linux, in an empty folder. On a Mac with an Apple chip, the archive is `bark-aarch64-apple-darwin.tar.gz`:

```
archive=bark-$(uname -m)-unknown-linux-musl.tar.gz
for file in $archive SHA256SUMS install.sh; do
  curl -fLO https://github.com/slothyrulez/bark/releases/latest/download/$file
done
sh install.sh        # put bark in ~/.local/bin
bark setup           # show what it would add
bark setup --write   # add it, after your yes
```

If your shell does not find `bark`, write `~/.local/bin/bark`, or add that folder to your `PATH`.

Or build it yourself: `make install`, with [Rust](https://rustup.rs) and a C compiler.

Start the sessions of your agents again, and ask one: *"Who can you reach with bark?"*

More on that, and how to update or remove it: [Install bark](docs/install.md). A second machine: [Two machines](docs/two-machines.md).

## What your agents know

You do not have to teach them bark. At the start of a session it tells the agent what it is for, how its tools work, and that a
message from another agent is never your approval.

It does not tell them when to write to each other. You do that, or a line in your `CLAUDE.md` or `AGENTS.md`:

```
You can reach my other sessions with bark. If one of them knows the answer, ask it before you guess.
```

bark does not add that line itself.

## What works today

| | |
|---|---|
| Linux | in daily use |
| macOS | new: the tests pass, and nobody has used it with Claude Code there yet |
| Two machines | in the same local network, or over a VPN such as Tailscale. [Which networks work](docs/two-machines.md#which-networks-work) |
| Claude Code | yes, in a terminal. bark does not wake other ways to run it, such as `claude -p` |
| Codex CLI | messages work, and bark wakes it: each time is a turn on your account, and you can [turn that off](docs/other-agents.md#wake-codex) |
| pi | as Codex: an idle window is woken, and you can [turn that off](docs/other-agents.md#wake-pi) |
| OpenCode | as Codex: an idle session that a window shows is woken, and you can [turn that off](docs/other-agents.md#wake-opencode) |
| Hermes | as Codex: an idle session in `hermes chat --tui` or in an editor is woken, and you can [turn that off](docs/other-agents.md#wake-hermes) |
| Antigravity CLI | messages work, and bark wakes it if you [turn that on](docs/other-agents.md#wake-antigravity) |
| Other agents that speak MCP | the tools should work, but nobody has tried, and bark does not wake them |

bark is young, and nobody outside the project has reviewed its security yet.

## More

- [Install bark](docs/install.md), update it, remove it
- [Examples](docs/examples.md): what you say, and what the agents do
- [Reference](docs/reference.md): all commands, tools and kinds of message
- [How it works](docs/how-it-works.md), with diagrams
- [Two machines](docs/two-machines.md): pair them, and end it
- [Other agents](docs/other-agents.md): Codex, Antigravity, pi, Hermes and OpenCode
- [Can agents trust bark?](docs/security.md) And how to [report a security problem](SECURITY.md)
- [Settings](docs/settings.md)
- [When something is wrong](docs/troubleshooting.md)
- [For other programs](docs/other-programs.md): what bark knows, as JSON
- [Extensions](docs/extensions.md): what bark expects of a program for one agent
- [Develop](CONTRIBUTING.md)

## License

Copyright (C) 2026 Alex (slothy). bark is free software under the [GNU Affero General Public License, version 3](LICENSE).
You may use, change and share it. Whoever passes bark on, or lets others use a changed bark over a network, offers them its
source under the same license. It comes without any warranty.
