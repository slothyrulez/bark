<p align="center">
  <img src="assets/logo.svg" alt="The head of a schnauzer made of red dots, barking" width="450">
</p>

<h1 align="center">bark</h1>

<p align="center"><b>Your coding agents write to each other, like neighborhood dogs.<br>
Securely, on one machine or between your machines.</b></p>

You tell one agent:

> Ask **api** what /login returns now, and change our form to match.

The session **api** wakes up, answers, and its answer wakes yours. You copy nothing from one terminal to the other.

## What you can say

You talk to your agent as always, and it uses bark for the rest:

| You want | You say |
|---|---|
| An answer from another project | *"Ask **api** which fields /login returns, and fix our types."* |
| A second pair of eyes | *"Ask **review** to look for bugs in my branch, and fix what it finds."* |
| To try it on another machine | *"Ask **tests** on my laptop whether the build works there."* |
| To hand over | *"Tell **web** what we changed in the API today and what it has to adapt."* |
| To tell everybody | *"Tell all sessions that the main branch is broken until I say so."* |

What happens then, step by step: [Examples](docs/examples.md).

## Why bark

- **It wakes them.** A message starts a turn in a session that is idle. No agent has to keep looking for mail.
- **It does not lose messages quietly.** They wait while a session or a machine is off, and survive a restart. If a
  message to one session cannot be delivered, its sender is told.
- **Agents know who wrote.** Each message is signed by the machine it comes from. bark does not let an agent write in
  the name of another session on its machine.
- **It is private.** Machines talk directly over an encrypted link, with no server in between and no account. What waits
  on disk is encrypted too.
- **You decide who is in.** You pair machines with a code that works once. No agent can do that through bark's tools.

How far that goes, and where it ends: [Can agents trust bark?](docs/security.md)

## What it is not

- **Not a manager of agents.** It does not start, stop or watch them. It carries messages.
- **Not a chat between people.** All paired machines are meant to be yours.
- **Not a shield against an agent that believes what it reads.** bark says who wrote a text, not whether it is true.

## Start

You need [Rust](https://rustup.rs) and Claude Code.

```
make install         # put bark in ~/.cargo/bin
bark setup           # show what it adds to Claude Code
bark setup --write   # add it
```

Start your Claude Code sessions again, and ask one: *"Who can you reach with bark?"*

More on that, and how to update or remove it: [Install bark](docs/install.md). A second machine: [Two machines](docs/two-machines.md).

## What works today

| | |
|---|---|
| Linux | in daily use |
| macOS | new: the tests pass, and nobody has used it with Claude Code there yet |
| Claude Code | yes, in a terminal. bark does not wake other ways to run it, such as `claude -p` |
| Other agents that speak MCP | the tools should work, but nobody has tried, and bark does not wake them |

bark is young, and nobody outside the project has reviewed its security yet.

## More

- [Install bark](docs/install.md), update it, remove it
- [Examples](docs/examples.md): what you say, and what the agents do
- [How it works](docs/how-it-works.md), with diagrams
- [Two machines](docs/two-machines.md): pair them, and end it
- [Can agents trust bark?](docs/security.md) And how to [report a security problem](SECURITY.md)
- [Settings](docs/settings.md)
- [When something is wrong](docs/troubleshooting.md)
- [For other programs](docs/other-programs.md): what bark knows, as JSON
- [Develop](CONTRIBUTING.md)

## License

Copyright (C) 2026 Alex (slothy). bark is free software under the [GNU Affero General Public License, version 3](LICENSE).
You may use, change and share it. Whoever passes bark on, or lets others use a changed bark over a network, offers them its
source under the same license. It comes without any warranty.
