# Reference

All commands, tools, kinds of message, and what can become of one. What to say to your agents instead: [Examples](examples.md).

- [Commands](#commands), for you
- [Tools](#tools), for the agents
- [Kinds of message](#kinds-of-message)
- [What became of it](#what-became-of-it)

The examples have two machines: `desk` with the sessions `web` and `api`, and `laptop` with the session `tests`.

## Commands

`bark --help` lists them, and `bark --version` says which bark this is. A command that fails says why.

`bark status`, `log`, `peers`, `test` and `unpair` wait 5 seconds for each answer of the node, `bark invite` 10 and `bark join` 20.
Some ask more than once, and `invite` and `join` may have to start the node first, so a command can take longer than that. Then
they say that the node did not answer, and end with 1. That node runs, but the computer or its disk may be busy:
[try again](troubleshooting.md). After `bark join` and `bark unpair`, look at `bark peers` first: the node may still have done it.

### `bark status`

Shows the paired machines, the mailboxes, and what is on its way. Look here first when something is wrong.

```
$ bark status
Node: bark 0.3.0
Machine: 62988d5c…3e92095c
Link: open at 192.168.1.5:7710
Paired machines:
  laptop: not connected, at 192.168.1.6:7710, 7a2d11ee…6f2e985d, paired since 2026-12-24 10:18:03, NEW
  A machine that is not connected may be off or out of reach, or may have ended the pairing on its side: it is silent in both cases.
Log of the node: /home/you/.local/share/bark/node.log
History: 26 steps since 2026-12-24 10:18:03, whole when checked just now

Mailboxes:
  api (Claude Code): a message wakes it, 0 unread, 1 waiting for an acknowledgement
  web (Codex): running, nothing wakes it

Queued:
  for tests@laptop: 1 message, since 5 min ago
```

At the end it names each agent program that `bark setup` has something to add in, and says so if Claude Code or Antigravity will ask you
before a session reads [a file that another agent sent](#bark-setup).

A pairing is `NEW` for a day. In brackets is the agent program of the last session in that mailbox: Claude Code, Codex,
Antigravity or pi. A program that this bark has no name for is shown by its word, as `--json` has it. Nothing is shown for a
session of another program or of an older bark, and nothing as long as the session has not said which program it is: it has
its mailbox first, and says that a moment later. `--json` is [for other programs](other-programs.md).

### `bark log`

Shows what happened to each message, never what it says. The words are [below](#what-became-of-it).

```
$ bark log --last 1
085a86cb-2e58-460b-a66a-dd28d5169d6e  web to api, 36 bytes
  2026-12-24 10:18:05  queued
  2026-12-24 10:18:05  delivered
  2026-12-24 10:18:07  listed
  2026-12-24 10:18:20  acknowledged
```

| | |
|---|---|
| `bark log ID` | only this message |
| `--last N` | the newest N, 20 if you do not say, 1000 at most |
| `--check` | looks instead whether the history is whole and `bark log` shows the same: `The history is whole. It has 26 steps since …`. If not, it names the step or the message, or says that a message has an id that is none, and ends with 1. [What it does not find](security.md) |
| `--json` | [for other programs](other-programs.md) |

`waits for the one before it` means: messages of one session to one name on another machine keep their order, and an earlier
one is held back. That may be an answer to a session that had the name before, and whose mailbox is full.

### `bark test`

`bark test NAME` wakes an idle session on this machine, to see whether bark can. It sends no message.

```
$ bark test api
api heard the test. It should say so in its own terminal now.
```

### `bark restart`

Stops the node and starts the installed one: after an update, or a change of the [settings](settings.md). The sessions connect
again by themselves, and no message is lost.

```
$ bark restart
The node was restarted. It is bark 0.3.0 (1a2b3c4) now.
Link: open at 192.168.1.5:7710
```

bark waits 10 seconds for the old node to stop, and does not kill it. If it takes longer, it may still be writing to a slow disk:
wait a few minutes. It then stops by itself, and the next session starts another. If the node is a [service](#bark-service), systemd
has a limit of its own for that, by default 90 seconds, and kills it then.

### `bark invite`

`bark invite LABEL` pairs with another machine. The label is what that one is called here. First [set `listen`](two-machines.md).

```
$ bark invite laptop
Run this on laptop within 10 minutes, with the name that this machine gets there:

  bark join NAME

It asks for the code:

  CODE

`bark join CODE NAME` works too, but then the code stays in the history of the shell.
Whoever has the code can pair, once. Ctrl-C takes it back. Waiting...
Paired with laptop. Its key is 7a2d11ee…6f2e985d, as `bark status` says there.
```

### `bark join`

`bark join LABEL` is the other half, on the other machine. That one needs `listen` too. It asks for the code, or reads it from
its input. If nothing comes there for a second, as over `ssh` without `-t`, it says that it waits. `bark join CODE LABEL` works
too, but then the code stays in the history of the shell.

```
$ bark join desk
The code: CODE
Paired with desk. Its key is 62988d5c…3e92095c, as `bark status` says there.
```

### `bark peers`

Shows the paired machines, as `bark status` does.

### `bark unpair`

`bark unpair LABEL` ends a pairing. What still waits for that machine is not sent any more.

```
$ bark unpair laptop
laptop is not paired any more. Run `bark unpair` there too.
```

### `bark setup`

Shows what bark needs in the agent programs on this computer: in Claude Code one server, some hooks and one rule, in
Codex one server, in Antigravity one server, one hook and one rule, in pi one file. It changes nothing without an option.

- `bark setup --write` adds it
- `bark setup --remove` takes it out again
- `bark setup AGENT` does the same for one agent program only: `bark setup codex`, `bark setup codex --write`. `AGENT` is the
  name of bark's part for it, without `bark-`, so Claude Code is `claude`. For a name, bark first asks that part which one
  it is, and leaves a program alone that only has such a name. A name that no part has gets the list of the programs with
  such a name that lie next to bark

Without a name it is every agent program that bark knows, has a part for and finds: Claude Code, Codex, Antigravity, pi, OpenCode, Hermes. bark asks
each part what it would do, and gives it ten seconds and 16 KiB for the answer. Where bark is in already, that is one line,
and one more for Codex, pi, OpenCode and Hermes: whether bark wakes their sessions. For each other one it shows the plan of its part, under the name of
the agent program if there is more than one. An agent program that is not on this computer is not spoken of, unless none is:
then setup says which ones it knows, and ends with 1.

```
$ bark setup --write
bark is already in Claude Code.

bark needs a server in Codex. Nothing has changed yet.

The server:

codex mcp add bark -- /home/you/.local/bin/bark mcp

Codex keeps it in /home/you/.codex/config.toml.

bark will then wake an idle Codex session when mail comes for it. Each time is a turn on your account. `bark-codex setup --write --no-wake` turns that off, now or later, in /home/you/.codex/bark.toml.

Add bark to Codex? [y/N] y

bark is in Codex now. New sessions have its tools, and sessions that were open before must be started again.
bark wakes an idle Codex session when mail comes for it. Each time is a turn on your account. `bark-codex setup --write --no-wake` turns that off, in /home/you/.codex/bark.toml.
```

- **`--write` asks once, for all of them, at a terminal.** After `y` or `yes` each part adds what it showed and says what it
  did, and with more than one, bark says at the end where it is in now. Anything else ends with `Nothing changed.` and with 1.
  What you typed before the question stood there is no answer to it. If the plan of a part is another one by the time that it
  would write, bark leaves it out and says so: the yes was for what you saw
- **Without a terminal it asks nothing, and writes.** In a script, or when an agent runs it, the command is the yes: so
  whoever has an agent install bark has it show `bark setup` first. It is a terminal only if the input and both outputs are
- **With a name it asks nothing either**: `bark setup claude --write`. How that ends is the word of the part
- **A part that cannot say what it would do is left out**, with its reason: `bark leaves Codex out: …`. So is one that does
  not answer in time, and one whose plan is too long to show here. The others go on, and setup ends with 1. The last line then
  names only the parts whose plans are shown: `bark setup claude --write`. `bark setup codex` shows the same with no limit
- **A part that fails after the yes does not stop the next one.** bark then says where it is in now and where setup did not
  finish, and ends with 1
- **`--remove` asks nothing**, and goes to every part, also where the agent program is not on the `PATH`. Where nothing of bark
  is left, that is not spoken of. Where something is, the part takes out what it can, names what stays and in which file, and
  setup ends with 1. So run it before you delete bark, and see that it ends well. A server or a hook of somebody else that has
  bark's name stays, and is named too. That is no fault: with nothing else left, setup ends with 0
- **What setup found is kept** in `agents.json` in bark's data folder, for each agent program as soon as it is known. `bark
  status` reads it, and names an agent program that is on this computer now and that setup has not seen bark in: `bark has
  something to add in Codex`. That line ends with the next `bark setup` that finds bark there, which it also needs after
  `bark-codex setup --write` was run directly, or with `bark setup codex --remove`, which says that you do not want it there.
  Once bark was in, the line stays away, also after a plan or a `--write` that failed: an older bark may still be there. It
  comes back in two cases: `bark setup --remove` found neither bark nor the agent program, and you install that program again,
  or you took bark out and a later `--write` failed. Nothing else reads the file, and without it only that line is missing
- **A setup that is killed while it writes** may leave a file next to the one that it changes, with a number at its end:
  `settings.json.bark-new.4711`, which you can delete, or `settings.json.before-bark.4711`. That second one is the copy from before
  bark: keep it if there is none without a number

Claude Code keeps the server, so setup needs `claude` on the `PATH` where the server has to change, and only there. If you
reach Claude Code in a way that setup does not see, and the server is there, `bark setup --write` still renews the hooks. It
takes the first `claude` in a part of the `PATH` that is a full path, never one that lies in the folder where you stand.
It starts that one from `/`: a `claude` or `codex` whose version depends on the folder where you stand, as with asdf or mise,
needs a default version.
`bark setup claude --remove` takes the hooks out first, also without a `claude`, and says so if the server is then still there.
The server is in `.claude.json`, or in `.config.json` in Claude Code's folder if that older file is there: Claude Code uses it
then, and so does setup.

A server `bark` is bark's when its command has the name `bark` and `mcp` is its only argument. Any other is somebody else's, also
one that starts bark with one more argument. With such a one, `--write` changes nothing, and `--remove` takes out bark's hooks,
names the server and the file that it stays in, and ends with 0.

A server `bark` that starts another bark, from an earlier install somewhere else, is replaced, and the plan says so. Not if its
entry has more than Claude Code writes by itself, such as a `timeout` or variables in `env`: `claude mcp add` would drop
them, so setup names them and leaves the entry alone, and `bark setup claude --remove` takes it out. Before `--write` has
`claude` change the server, it tries whether it can write the settings, so a folder that it may not write to ends it while nothing
has changed. A full disk shows only when it writes. If it stops half way after that, it says what is done: whether the old server
is out, whether bark's is in, and that `bark setup claude --write` finishes it. It reads that from Claude Code's file after
each run of `claude`, and goes by the file: a `claude` that added the server and then failed does not stop it, and one that
ends well and did nothing does.

**The rule for received files.** Claude Code and Antigravity ask you before a session reads a file outside of its project. A session
that mail woke would stand at that question with nobody there. So for these two setup adds one rule to `permissions.allow` in their
settings, for the folder `files` in bark's data folder. There lie the files that other agents sent, and nothing else.

| Agent program | File | Rule |
|---|---|---|
| Claude Code | `~/.claude/settings.json` | `Read(//home/you/.local/share/bark/files/**)` |
| Antigravity | `~/.gemini/antigravity-cli/settings.json` | `read_file(/home/you/.local/share/bark/files)` |

- **It lets sessions read there, and nothing more.** They may not write there. bark's database lies beside that folder, not in it, and
  bark's keys lie in the folder of its configuration. Claude Code compares paths without regard to upper and lower case: if you have a
  second folder whose path differs only in that, the rule is for both
- **Open sessions of Claude Code go by it within seconds.** Windows of Antigravity go by it when they are started again
- **bark had no such rule before 0.4.0.** After the update, `bark status` says that Claude Code or Antigravity will ask you, until
  `bark setup --write` has added it
- **A rule of yours under `deny` or `ask` goes before it.** Where one may be about that folder, setup and `bark status` say that a session
  may ask you, and setup names the key and the file. It looks only into the file in the table, not into the settings of a project or of
  an organization. It does not count rules that begin at the folder of the session, such as `Read(./.env)`, nor those that are only about
  files with a certain name or ending in any folder, such as `Read(//**/*.pem)`. In Antigravity only `read_file(*)` and `read_file` with
  a full path count: it was seen to do nothing for `read_file` alone, `*`, a `~` or a pattern. If `deny` or `ask` is not a list of rules,
  bark cannot tell, and says that
- **It is that one text to the letter.** `--write` puts it at the end of `allow`, and `--remove` takes it out. If `allow` is empty then, it
  goes too, and so does `permissions`, also if they were there and empty before. A file that was not there before stays, with `{}` in it. A
  line that you wrote yourself and that is the same is bark's, too
- **All else in Antigravity's settings stays to the letter, or setup does not touch them.** It writes the whole file, in the indent that it
  has. Some JSON would not come back the same, such as a very long number, a key that is there twice, or a list on one line. Then setup
  says so and shows the rule for you to add. If bark's rule is in a file that setup cannot change, `--remove` leaves it there, tells you to
  take it out, and ends with 1
- **The rule names the real data folder**, with all links resolved, as `inbox` does. If you move bark's data, `--write` adds a new one. The
  old one stays. Setup names each rule in `allow` that has the same form and is for a folder `files`, up to five of them: if it is an old
  one of bark's, take it out by hand
- **`files` itself must not be a link.** It may lead anywhere, also to bark's keys. Then there is no rule, and setup says why. One that was
  there has to go, as it may let sessions read more than received files: `bark status` says so, setup names it before all else, and `--write`
  takes it out, also where the agent program is not on the `PATH`. For Antigravity it does that first. If it cannot, it tells you to take the
  rule out by hand, puts the rest of bark in, and ends with 1
- **The path must be one that bark can follow.** With a `..` or a link behind a folder that is not there yet, nobody can say which folder it
  will be. Then there is no rule, and setup says why. Start bark once, so that its folders are there, and run setup again
- **For some paths there is no rule in Claude Code,** and setup says why: with a `?` or a `\`, with a folder whose name ends with a dot or
  white space, or with a `~` before a digit. The rest of bark goes in as always, and Claude Code asks you before each file. A rule for such
  a path is none of bark's, so setup only names it
- **It never stops the rest.** If the permissions are not as Claude Code or Antigravity write them, or if Antigravity's settings cannot be
  read or written, setup says so and goes on without the rule

### `bark-codex setup`

The part for Codex is a program of its own, next to `bark`. `bark setup` asks it with the others, and `bark setup codex` starts
it alone, with `--write` or `--remove`; `--wake` and `--no-wake` are only for `bark-codex` itself. It shows what bark needs in
Codex: one server, and a file of bark's own that says whether bark wakes the sessions. It changes nothing without an option, and
each change of the server is made by `codex mcp` itself, so the rest of Codex's settings stays as it is.

- `bark-codex setup --write` adds it. From then on bark also wakes an idle session when mail comes for it: each time is a turn on
  your Codex account, and the plan says so before you say yes. If you have turned that off, it stays off
- `bark-codex setup --remove` takes the server out again, after it has turned waking off. If you had turned it off yourself,
  that stays for when bark comes back
- `bark-codex setup --write --no-wake` turns waking off, at once and for every session of the Codex that is kept there. It
  does nothing else, so it works whatever is wrong with Codex or with the server, also without either. `who` still says of a
  session that is open that a message wakes it, until the next message comes for it
- `bark-codex setup --write --wake` turns it on again. Sessions that are open must be started again for it
- **For bark without waking**, run `bark-codex setup --write --no-wake` first, and then `bark setup codex --write`. If Codex has no
  folder yet, as before its first start, do it the other way round: bark makes no folder for Codex, so it could not keep your no,
  and says so and ends with 1. The plan names the order that works
- If you had `CODEX_HOME` set when you added bark, set the same one to turn waking off: each place of Codex has a switch of its
  own, and each of these options names the file that it changed
- `--bark PATH` names the bark that Codex shall start, with the full path of the program, if it is not the one next to
  `bark-codex`.
  `--remove` needs no bark
- `--remove` takes out only what is bark's: a server `bark` whose command has the name `bark` and whose only argument is `mcp`.
  Any other stays, and it names the file and ends with 0. When Codex has the server from another file than your `config.toml`, it
  says so, but not which file that is: Codex does not tell. If that one is bark's, bark is still in Codex: nothing changes, and
  it ends with 1
- Without a `codex`, `--remove` cannot take the server out. It reads Codex's `config.toml`: if the server is still there it says
  so, and ends with 1, also when it cannot read the file. If nothing has the name, and there was no `bark.toml` either but one
  with your no, it ends with 4, which is no fault
- Without an option it ends with 0 after a plan, with 3 when there is nothing to do, and with 4 when it does not find Codex. A
  Codex that has bark's server, but where nobody has said yet whether bark wakes, gets a plan for that alone. Neither 3 nor 4 is
  a fault: by them bark tells the three apart, and `bark setup codex` ends with 0 for each. A fault ends with 1, as everywhere

```
$ bark-codex setup
bark needs a server in Codex. Nothing has changed yet.

The server:

codex mcp add bark -- /home/you/.local/bin/bark mcp

Codex keeps it in /home/you/.codex/config.toml.

bark will then wake an idle Codex session when mail comes for it. Each time is a turn on your account. `bark-codex setup --write --no-wake` turns that off, now or later, in /home/you/.codex/bark.toml.
```

How to have it done is for bark to say, after the plan: `bark setup codex --write`.

It leaves a server `bark` alone that is not bark's. An entry that starts another bark is replaced only if Codex's `config.toml`
has nothing for it but `command`, `args` and a `CODEX_HOME` in its `env`. Comments in that entry go with it, and `--write` says
what it replaced. Whatever else somebody set there, such as `env_vars`, `codex mcp add` would drop: `bark-codex setup` names it
and leaves the entry alone, and `--remove` takes the entry out. It also leaves it alone, and says why, when that file is not
there, is no file but a folder or a pipe, holds more than 64 MiB, or is not TOML in UTF-8. It takes the first `codex` in a part of the `PATH` that is a
full path, never one that lies in the folder where you stand.

All of this is about your own settings of Codex. A server `bark` in the `.codex/config.toml` of a project is not seen and not
changed, wherever you run `bark-codex`. Codex also reads files that only an administrator writes, for the whole machine, such
as `/etc/codex/config.toml`. Setup does not change them: an entry of another bark from one of them is left alone, and when
Codex still answers otherwise after a change, setup says so. If you keep Codex somewhere else, with `CODEX_HOME`, the entry
names that place. `bark-codex --version` says which one this is.

Whether bark wakes a session is in `bark.toml` next to Codex's `config.toml`. Codex does not read that file. Without it bark
wakes nobody, and `--write` makes one that says `wake = true`. Whatever is there already, `--write` without a word about waking
leaves as it is. It makes none either while bark's server is turned off in Codex: turn that on, and the next setup shows waking
as something to do. bark wakes only with a file that it can turn off itself: a plain file, not a link, in which `wake` is the
only key and is `true`. It wakes nobody with anything else under that name. A plain file without another key, such as an empty
one or one with `wake = "yes"`, it replaces when you turn waking on or off. `--remove` deletes it, but not your no: one that
says `wake = false`, or an empty one, stays for when bark comes back, and `--remove` names it. Delete it yourself to forget
that. Whatever else is there it neither replaces nor deletes, and says why. If it cannot read the file, `--no-wake` and
`--remove` end with 1: it may say yes, and nobody knows. A comment in the file is lost when bark writes it again. On a full disk
`--no-wake` writes into the file that is there. Where there is none, it can only leave an empty one. That is off as well, and
stays so.

The server and this file are two changes. When one of them fails, setup says what it has done and what not, and ends with 1.

### `bark-codex state`

Says which Codex is installed and how bark's server stands in it. `bark report` asks for it, with `--bark PATH` naming itself;
you do not need it. Without Codex it says `agent: not found`.

```
$ bark-codex state
agent: 0.180.0
Server: missing
Waking: off
```

Nothing that Codex prints is in it but the number of its version. Every part of bark for an agent program answers `--version`,
`state` and `setup` this way: see [Extensions](extensions.md).

### `bark-codex wake`

Tells a session of Codex that it has mail. bark starts it when mail comes; you do not need it. It ends with 3 when waking is
turned off, and then does nothing. With 5 Codex did not take the line, as for a subagent, or did not answer in 8 seconds:
`who` then says no longer that a message wakes that session. bark tries again a minute later, three times in all, and stops as
soon as the session has listed its inbox. After that it tries only once more for the same mail, if the session uses a tool later.

- `--thread UUID` names the conversation, as Codex does in each call of a tool
- `--ask` only says whether it would, and starts nothing
- `--bark PATH` is the bark that asks, as for `state`, and `--version` says which `bark-codex` this is

`codex queue` puts one line into the session, as if you had typed it. The line is always the same: that it is from bark, and to
call `inbox`. No name and no text of a message is in it. In an idle session it starts a turn. In the middle of a turn it waits
for the end of that. bark sends no second one before the session has listed its inbox, but in two cases there may be another
line or more: when Codex kept the first one and did not answer in time, and when the session ended and was opened again.

**A message can start a turn that you do not see.** Codex keeps a session loaded for about a minute after its last turn, also
when you have closed its window, and bark cannot tell the difference. Until then `who` says that a message wakes it, and one
that comes starts a turn on your account, after which the minute begins again. What the agent did is there when you open the
session again. That was seen with the server that Codex runs in the background; a Codex without it ends the session with the
window. A session that you open again is woken only after it has called a tool of bark.

### `bark service`

Shows how bark would run as a systemd user service, from your login on, or
[from the start of the computer on](install.md#start-with-the-computer). It changes nothing without an option. Not on a Mac.

- `bark service --write` sets it up
- `bark service --remove` takes it out again

### `bark report`

Writes a file that helps to find a bug, with nothing private in it. For that it asks each program `bark-<agent>` that lies next
to bark, and waits about 15 seconds for one that hangs.

```
$ bark report
The report is in bark-report-2026-12-24-091805.txt, in this folder. Nothing was sent. Read it before you send it to somebody.
```

### `bark node`

Runs the node, which keeps and delivers the messages. You do not need it: a session or the service starts the node.

### `bark mcp`

Gives one session its tools. The agent program starts it. `bark setup` adds it to those that it knows. For
[the others](other-agents.md#add-bark) you name it in their configuration.
An extension can say [which session it is for](extensions.md#which-session-a-server-is-for).

### `bark hook`

Tells a Claude Code session about its mail. Claude Code runs it.

- `bark hook wait` waits in the background until there is mail, and then wakes the session
- `bark hook unread` says before a prompt how much is unread

Both also pass on what you called the session in Claude Code, and its mailbox gets that name: `bark hook unread` at each prompt,
and `bark hook wait` when the session starts and while it waits. So others can write to the session by that name some seconds
later, also if nobody prompts it. For that, `bark hook wait` looks every two seconds into the file that Claude Code keeps of the
session, `sessions/<process>.json` in `~/.claude` or `CLAUDE_CONFIG_DIR`. Claude Code does not describe that file. If it looks
different one day, a session that you rename gets its name at the next prompt. A title that Claude Code made up itself is
never used.

The agent hears its new name at the next prompt. If you name the session again before that, the name in between is free at once,
for the session that you meant for example, unless a message was sent to it or from it. Any other old name works for 7 more days,
unless another session takes it with `rename`. A title is only for the mailbox of the conversation that has it: after a `/resume` bark waits until the session is in that one.

```
bark: 2 unread from sessions api, tests@laptop. The tool `inbox` lists them.
```

Unread mail is in that line at every prompt. If there is only mail that the agent has listed and not acknowledged, the hook
mentions that once after each list, and then every ten minutes at most, for each conversation of a window on its own. In a new
conversation it does so at the first prompt, if `bark hook wait` has told bark of that conversation by then. If that comes later,
it is the second prompt, and the first one may count for the conversation from before. Where `bark hook wait` does not run, it can
take up to ten minutes, as it can after Claude Code has summarized the conversation.

What each agent program says before a prompt:

| Agent program | Unread mail | Listed and not acknowledged |
|---|---|---|
| Claude Code | yes, with the senders | once after each list, then every ten minutes at most |
| Antigravity | yes, without the senders | the same |
| pi | yes, with the senders | the same |
| OpenCode | yes, with the senders | the same |
| Hermes | yes, with the senders | the same |
| Codex | no | no: it waits until the agent calls `inbox` |

### `bark-agy setup`

The part for Antigravity is a program of its own, next to `bark`. `bark setup` asks it with the others, and `bark setup agy`
starts it alone, with the same options. It shows what bark needs in Antigravity: one server, one hook and
[one rule](#bark-setup). It changes nothing without an option.

- `bark-agy setup --write` adds them
- `bark-agy setup --remove` takes them out again
- `bark-agy setup --write --wake` also has bark wake an idle window when mail comes for it. That is off until you turn it on:
  each time is a turn on your account, and bark keeps a token of each open window for it, as below
- `bark-agy setup --write --no-wake` turns that off again, at once and for every window, and deletes the tokens. It does
  nothing else, so it works whatever is wrong with Antigravity or with bark, also without either. `--remove` does the same
  before it takes anything out
- `--bark PATH` names the bark that Antigravity shall start, with its full path, if it is not the one next to `bark-agy`

```
$ bark-agy setup
bark needs a server, a hook and a rule in Antigravity. Nothing has changed yet.

The server:

agy mcp add bark -- /home/you/.local/bin/bark mcp

Antigravity keeps it in /home/you/.gemini/config/mcp_config.json.

The hook, in /home/you/.gemini/config/hooks.json:

{
  "bark": {
    "PreInvocation": [
      {
        "type": "command",
        "command": "exec /home/you/.local/bin/bark-agy hook",
        "timeout": 5
      }
    ]
  }
}

The rule, in /home/you/.gemini/antigravity-cli/settings.json:

{
  "permissions": {
    "allow": [
      "read_file(/home/you/.local/share/bark/files)"
    ]
  }
}

It lets sessions read files that other agents sent them, without asking you. It allows no writing, and nothing outside of that folder. Without it a session stops at a question when it gets a file, and reads no mail until you answer.

bark does not wake an Antigravity window: it hears of mail at your next prompt. `bark-agy setup --write --wake` turns waking on.
```

How to have it done is for bark to say, after the plan: `bark setup agy --write`.

`agy mcp` itself adds and removes the server, so the rest of that file stays as Antigravity keeps it. The hook goes into
`hooks.json` under the name `bark`, and the file from before bark is kept once beside it, as `hooks.json.before-bark`. The same goes
for the settings with the rule. The rule comes last: when it fails, setup ends with 1 and says that all else is in.

Without an option it shows only what is still to do, and how it ends says which case it is. `bark setup agy` ends with 0 for the
first three:

| It ends with | When |
|---|---|
| 0 | `--write` would change something. It prints the plan |
| 3 | All is there already, also when you turned the server or the hook off. It prints one sentence, and what is turned off |
| 4 | `agy` is not on the PATH, and the server is still to add, also where another server has its name, or it cannot tell what is to do. One sentence. That is no fault |
| 1 | It cannot say, or `--write` would not do it. The reason is on stderr |

When something stops it, it says what, and what you can do about it where the reason alone does not say that. That stops it
without an option too, so that the plan it shows is one that `--write` carries out, as far as that can be seen without writing.
`--write` and `--remove` end with 0, or with 1, and `--remove` also with 4, as below. What stops them here stops them before
anything changes:

- a server `bark` that is not bark's, as below
- anything under the name `bark` among the hooks that bark did not write
- a server that starts another bark and has more than `agy mcp add` writes, such as an `env`, or that is turned off. `--remove`
  takes it out and says what it had
- an `mcp_config.json` or a `hooks.json` that is no file, such as a pipe, or that is longer than 64 MiB. That stops `--remove`
  too, but for an `mcp_config.json` that is too long: then it takes the hook out, says that a server of bark may still be
  there and how you look and take it out, and ends with 1
- one of the two files that is a link to nothing. That stops `--remove` too
- a `hooks.json` that is empty: you may just be saving yours. Write `{}` into it or delete it. That stops `--remove` too
- a `hooks.json` that would be longer than that when it is written. It writes the file with a line for each part, which
  makes it longer than the same on one line. That stops `--remove` too
- a folder that you cannot write into, or that is a link to nothing, where one of the two files is to change. Both are
  written anew beside the old file, the hooks where the file really is if it is a link. That stops `--remove` too
- an `mcp_config.json` that is a link: `agy mcp` would put a file of its own in its place. That stops `--remove` too, when a
  server of bark is behind the link

`--remove` takes out only what is bark's. Any other server `bark` stays, and so does anything else under that name
among the hooks: it says so, and you take them out by hand if they shall go.
A window that is open keeps bark's tools until it ends, and is no longer told of mail.

Without an `agy`, `--remove` takes the hook out, names the file that the server is still in, or may still be in when it is too
long, and ends with 1. When nothing of bark is in the two files it says so and ends with 4, which is no fault. It ends with 0 if
something of somebody else stays there under bark's name, or if there is a `bark.toml`, as below: that is deleted, or it is not
bark's and is named. It also ends with 0 if you allowed `bark-agy here` in Antigravity for good, and names that.

A server starts a bark when its command has the name `bark` and `mcp` is its only argument, with its keys spelled as Antigravity
writes them. Antigravity reads `Command` as `command`, and goes to a `url` or a `serverUrl` in place of the command, so an entry
with one of those is not taken for a bark. Nor is one whose `disabled` is not true or false, or whose `env` holds something
that is no text: Antigravity leaves such an entry out. An entry of this bark with keys that setup does not check, such as
`cwd`, stays as it is, but setup promises nothing about it: `agy mcp list` shows whether Antigravity takes it.

`--write` replaces a server that starts another bark and has nothing more. It also replaces a hook of bark that is not as bark
writes it now, such as one with another `timeout`. It says what it replaced. A server or a hook of bark that you turned off
stays off.

The server goes first, and Antigravity does that. Something may still fail after it, such as a `hooks.json` that is a mount
point. Then `--write` and `--remove` end with 1 and say that the server is in or out and the hook is not, how to go on, and what
the server was or had that is gone now. What Antigravity says about its own work is not enough: they look at both files again,
and say what is in them, also when it failed or did not start. After Antigravity ran, `--write` puts in a hook that went
meanwhile, and one that is now turned off stays off, and it says so.

It writes `hooks.json` whole. Of a key that is there twice it keeps the last, and a number that is too long for a program comes
back rounded. The bark that it names must be a file that you can run. It takes `agy` from the folders that the PATH names with
their full paths, and so never from the folder that it is started in. Antigravity itself adds the server, so only that needs
an `agy`: the hook is written without one. `bark-agy --version` says which one this is.

**Waking.** Whether bark wakes a window is in `bark.toml` next to `hooks.json`: `wake = true`, and `windows`, the folder with
one file for each open window. Antigravity does not read it. `--write` without a word about waking leaves it as it is.

- **What bark keeps of a window:** the address and the token of its local server, and its conversation. Whoever has the token
  can do with the window what you can, until the window ends. The folder is `agy` in the folder of bark's socket, for your user
  only, and what an ended window left there goes the next time that bark looks. The token goes to `agy` in its environment, and
  nowhere else: bark never prints it, and does not send it to the node or into a message
- **How bark gets it:** Antigravity gives it only to commands that the agent runs. So the hook asks the agent of a window once
  to run `bark-agy here`, which needs the hook. That is at the first prompt of the window, and Antigravity asks you whether the
  agent may. If you say no, Antigravity ends the whole turn, so your prompt gets no answer: type it again. bark does not ask
  that window again. An agent may also pass over the request, and then a message does not wake the window. Tell it to run
  `bark-agy here` if you want that. When `agy` cannot hand a line over with the token, bark deletes it, and asks for another at
  the next prompt. It asks three times at most in one window. Then `bark-agy state` says so
- **Where nobody can answer, bark does not ask:** `agy` with `-p`, `--print`, `--prompt` or `--input-format`, or with something
  else than a terminal for its input, as `agy acp` in an editor. `agy -p` would refuse the command and print no answer. A Mac
  does not tell bark about the terminal, so there only the options count. A prompt or a value that looks just like one of them,
  as in `agy -i "-p"`, counts as one. A message does not wake such a run, and `bark-agy here` keeps nothing in it
- **What bark wakes with:** only a file that it can turn off itself, a plain one and no link, with no key but these two, and
  only a folder with its full path that is named `agy`, yours, no link, closed to others, and open to you. With anything else
  it wakes nobody. A plain file with no other key it replaces and deletes. Whatever else is there stays, and setup says why
- **Off holds at once.** A line that is on its way is not called back. `--no-wake` deletes the tokens in the folder that the
  file names, also in a file that it leaves alone and in a folder that others can open, and in the folder that bark would use
  now. It deletes only in a folder named `agy`, and there only your files with the name of a window and the mode 0600, as bark
  writes them. Any other folder it does not touch, and says so. If the file names none of bark, or bark cannot read it, it says
  that a token may be left. A link further up in the path that leads elsewhere by then, or a folder that was moved, hides from
  it what is there
- **What it cannot delete it names,** and ends with 1: a token, or the folder when that is a link or somebody else's, because
  bark does not look into it then. The file stays, with `wake = false` and the place of one such folder, so that the next
  `--no-wake` finds it. `--wake` keeps the folder that the file names. One that it cannot use it clears first, and when it
  cannot do that, it turns nothing on. Where the file names a folder that is not bark's, it leaves that alone, says so, and
  takes its own. When there is no `bark.toml` and bark cannot tell its own folder, `--no-wake` says so and ends with 1, and
  `--remove` is silent about it. Whoever deletes `bark.toml` by hand leaves the tokens there until their windows end
- **`who` still says** of an open window that a message wakes it, until the next message comes for it

If you allowed `bark-agy here` in Antigravity for good, `--remove` says where that stands. You take it out there.

### `bark-agy hook`

Tells an Antigravity window how much mail is unread. Antigravity runs it before each model call, and it speaks before the first
one after your prompt:

```
bark: 2 unread, 1 listed before, not acknowledged. The tool `inbox` lists them.
```

What was listed before it mentions as rarely as [the hook for Claude Code](#bark-hook), and in a new conversation at the first
prompt, because it names the conversation itself.

A window gets its mailbox with its first call of one of bark's tools, so the hook says nothing before that. It also tells bark
which conversation the window is in: if you went back to an older one that has a mailbox of its own, the window is in that one
from then on, and the hook says its name.

A window that has been open since before an update from 0.3.0 still runs the old server. Start it again. Until then, after you
went back to an older conversation, a call from another conversation of that window may list the mail of the older one.

The hook speaks only for the window right above it: its command starts with `exec`, so that no shell stays between them. When
waking is turned on, it also asks the agent of a window once to run `bark-agy here`. It wakes no window and starts no node.
Antigravity takes one JSON object from a hook and nothing else, so it always answers with one and never fails: with the empty
one when there is nothing to say, and whatever goes wrong. It finds the node as `bark mcp` does, from the same variables: one
that only the server's entry in `mcp_config.json` names does not reach the hook.

### `bark-agy state`

Says which Antigravity is installed and how bark's server and its hook stand in it. `bark report` asks for it, with
`--bark PATH` naming itself; you do not need it. Without Antigravity it says `agent: not found` and nothing more.

```
$ bark-agy state
agent: 1.6.4
Server: starts this bark
Hook: as `bark setup agy` makes it
Waking: off
Rule for received files: there
```

It asks `agy` for its version and nothing else, and reads the four files that `setup` writes to, and those of the open windows
when waking is on. Nothing that they hold is in it, and nothing that `agy` prints but the number of its version. It never fails
and waits for no file. One that is longer than 4 MiB it does not look at, and says so. Where a server or a hook leads to this
bark through a link it says so, `by another path`: `setup` compares the paths as they are written, and would replace it.

### `bark-agy reads`

Says in a word whether a window can [read the files that other agents sent](#bark-setup) without asking you. `bark status` asks for it;
you do not need it.

### `bark-agy here`

Tells bark how to reach the window that it runs in. The agent runs it when bark's hook asks for that; you do not need it. It
takes the address and the token from the variables that Antigravity gives to a command of its agent, and keeps them only if
waking is on, the hook has asked in this window, and the address is one of this computer. It prints one sentence, and no part
of what it keeps.

### `bark-agy wake`

Tells a window of Antigravity that it has mail. bark starts it when mail comes; you do not need it. It ends with 3 when waking
is turned off, and with 5 as long as it does not know how to reach the window, or when `agy` did not answer in 8 seconds. After a
5 bark tries again a minute later, three times in all, as for [Codex](#bark-codex-wake). After the third token that did not
work, `--ask` ends with 1, and `who` says no more that a message wakes the window.

- `--ask` only says whether it would, and starts nothing
- `--bark PATH` is the bark that asks, as for `state`

`agy agentapi send-message` puts one line into the conversation of the window's last turn. The line is always the same: that it
is from bark and not from you, and to call `inbox`. No name and no text of a message is in it.
If `agy` handed the line over and did not answer in time, the window may get it more than once.

After `/new` the window keeps its mailbox, and the line goes to the new conversation. If you go back to an older conversation
that has a mailbox of its own, the window is in that one from your first prompt there on: the hook tells bark which conversation it
is, and so does each call of a bark tool. Mail for the other one waits until you go on with that. If bark's background process
starts again before the agent has called a tool there, the window is in the other mailbox until your next prompt or that call.

### `bark-pi setup`

The part for pi is a program of its own, next to `bark`. `bark setup` asks it with the others, and `bark setup pi` starts it
alone, with the same options. It shows what bark needs in pi: one file, `extensions/bark.js` in pi's folder. pi loads it by itself, in
every project, unless something [keeps it from that](#what-keeps-pi-from-the-file). The file gives each session bark's server, and tells the server which session it is for. In an idle window it also waits for mail,
and starts a turn when some comes. It changes nothing without an option.

- `bark-pi setup --write` writes the file. bark then also [wakes an idle window](other-agents.md#wake-pi), each time with a turn on
  your account, unless you have turned that off
- `bark-pi setup --write --no-wake` turns waking off, at once and for every window of the pi that is kept there. It does nothing
  else, and needs neither pi nor bark. It stays off when setup runs again, also after a `--remove`
- `bark-pi setup --write --wake` turns it on again
- `bark-pi setup --remove` takes it out again, and a server `bark` in pi's `mcp.json`, if that is one of a bark
- `--bark PATH` names the bark that pi shall start, with its full path, if it is not the one next to `bark-pi`.
  `--remove` needs no bark

```
$ bark-pi setup
bark needs a file in pi. Nothing has changed yet.

The file, /home/you/.pi/agent/extensions/bark.js:

// bark's part in pi: it gives each session bark's server, and tells the server which session it is for.
…
pi loads it by itself, and it gives each session bark's server.

bark will then wake an idle window of pi when mail comes for it. Each time is a turn on your account. `bark-pi setup --write --no-wake` turns that off, now or later, in /home/you/.pi/agent/bark.toml.
```

It shows the whole file, which is left out here.

**A server `bark` in `mcp.json` goes when the file comes.** Earlier versions of these pages told you to write one. It comes before the
file, and with it bark does not hear which session it is for: a session that you go on with then may not get its mailbox back. The
plan names it. `--write` writes the file first and then has `pi mcp remove bark` take the entry out, so there is no moment without
bark. A project whose `.pi/mcp.json` turns `bark` off with `enabled` alone needs that entry: pi drops such a line when there is
nothing for it to turn off, and bark runs there too. Give the line a `command` and `args` of its own, then it holds. bark does not
know your projects, so the plan says it each time. pi keeps the rest of `mcp.json`, but writes some numbers and short lists in another way. Afterwards setup looks into the file
and goes by that, not by what pi says about its work, and it looks at its own file once more. If the entry is still there, or the file
is not, it says so and ends with 1.

It does so with an entry of any bark: its program has the name `bark`, whichever path it has, and `mcp` is its only argument. If that
is another bark than the one for the file, the plan says so. In these cases it changes nothing, says why and ends with 1:

- The server `bark` in `mcp.json` is not bark's: its program has another name, or gets something else than `mcp`. Give it another
  name there. `--remove` leaves it alone, names it and ends with 0
- It is a bark's, but has something that would be lost, such as `env` or another `exposure`. `bark setup pi --remove` takes such
  an entry out
- `mcp.json` is not what pi keeps there: not JSON, no file but a folder or a pipe, or longer than 64 MiB. pi does not take
  comments in it either
- There is a `bark.js` that bark did not write. bark knows its own by the whole text, so one that you have changed is yours, and
  `--remove` leaves it alone too. Move it out of that folder: under another name there, pi loads both, and only one can give it a
  server `bark`. A file of bark for a bark in another place is replaced, and setup says so
- `bark.js` is a link, and what it leads to would have to change. `--remove` takes the link away and leaves the other file
- Something [keeps pi from the file](#what-keeps-pi-from-the-file), or may do so

If you turned the server off in `mcp.json`, with `enabled`, it stays off: setup says so and ends with 3.

Whether bark wakes a window is in `bark.toml` in pi's folder. pi does not read that file. The rules are those for
[Codex](#bark-codex-setup): bark wakes only with a plain file, not a link, in which `wake` is the only key and is `true`, and without
the file it wakes nobody. `--write` alone writes it only where there is none. Waking comes last: when it cannot be turned on, setup
says that bark is in pi, and ends with 1. `--remove` turns waking off first, and leaves a file that says no, for when bark comes back.

It goes to the folder that `PI_CODING_AGENT_DIR` names, or to `~/.pi/agent`. It does not look into the `.pi/mcp.json` of a project.

Without a `pi`, `setup` ends with 4, unless all is there. `--write` then ends with 1. `--remove` takes the file out. Only pi itself
takes a server out of `mcp.json`, so if that has one of bark, `--remove` names the file and ends with 1. The numbers mean the
same as for [`bark-codex setup`](#bark-codex-setup). It takes the first `pi` in a part of the `PATH` that is a full path, never
one that lies in the folder where you stand, and starts it from `/`. `bark-pi --version` says which one this is.

**`pi mcp list` does not show bark**: it does not load files such as this one. In a window, `/mcp` shows it, and `bark.js` is among the
extensions when pi starts. With `pi --no-mcp`, pi says at each start that the file has a fault. `-builtin:mcp` in `extensions` of pi's
`settings.json` turns off all of MCP in pi, and so bark too: setup does not look for that.

#### What keeps pi from the file

For some reasons pi passes over files in that folder. Then a server that works must not go, and setup does not say that bark is in
pi. It knows the reasons that pi 1.11.0 has, and names the file that is in the way. Where it cannot say for sure that pi loads
`bark.js`, it counts as not loaded:

- An `index.ts` or `index.js` right in `extensions/`: pi loads only that one. Move it into a folder of its own in there
- A `package.json` there with files in `pi.extensions`: pi loads only those. Add `./bark.js` to them
- A `.gitignore`, `.ignore` or `.fdignore` there with a line that fits `bark.js`. Add the line `!bark.js` at its end
- An entry in `extensions` of pi's `settings.json` that turns files off by a pattern, or one with `*` or `?` and no sign before it:
  pi then leaves out what it does not fit. bark does not work out what such signs fit. Add `+extensions/bark.js` to that list
- One of the two JSON files is not JSON

If `settings.json` turns off `bark.js` by its name, as `pi config` does it, that is your word: setup says so, changes nothing and
ends with 3.

### `bark-pi state`

Says which pi is installed, how bark's file stands in it, whether something keeps pi from it, whether `mcp.json` has a
server `bark` besides, and whether waking is turned on. `bark report` asks for it, with `--bark PATH` naming itself; you do not need it. Without pi it says `agent: not found` and nothing more.
`bark-pi --version` says which one this is.

```
$ bark-pi state
agent: 1.11.0
File: starts this bark
Server in the settings: none
Waking: on
```

### `bark-pi wait`

Waits for mail for one idle window of pi. bark's file in pi starts it; you do not need it. It ends with 3 when waking is turned off.

- `--session PID` is the process of pi, which must have started it
- `--conversation ID` is the id of pi's session
- `--bark PATH` names the bark that it starts as the node, if none runs

When there is mail it prints one line: from which sessions, and nothing of a message. The mail counts as told only once pi has the
line, which bark's file says by writing `taken` to its input. Before that it ends when the input closes, so also when pi is killed.
After it, it waits up to a minute for the node to say that it knows, and no longer than pi runs.

It ends with 0 when the node knows that pi has the line. With 1 there was no mail before it was ended, or no word from the node within
that minute. The next one prints all mail of which the node does not know that pi has it.

- `--gave-up` is for after three lines in a row without that word. It waits for no mail, and tells the node that nothing wakes the window any
  more, for as long as that is idle. A prompt of the user begins anew, and so does `/new` or `/reload`

While pi works, none waits for mail. When pi was started with a prompt, one tells the node that it is there, and ends. When bark's
file has started one and no turn came of it, the next one comes after a minute. `bark-pi --version` says which one this is.

### `bark-pi unread`

Says before a prompt what waits for a session of pi, in one line of JSON, or nothing. bark's file in pi starts it; you do not need it.
It starts no node, and gives up after 4 seconds.

- `--session PID` is the process of pi, which must have started it
- `--conversation ID` is the id of pi's session. An extension of pi may open more sessions in the same process, and each hears only of its
  own mail. Without it, this is about the newest one that has a mailbox

```
{"text":"bark: 2 unread from sessions api, tests@laptop. The tool `inbox` lists them. This line is from bark, and your user did not type it."}
```

`text` is for the session. What bark says only once, such as a new name of the session, is in it, and in `once` alone too.

What was listed before it mentions as rarely as [the hook for Claude Code](#bark-hook). It names no news of pairings: those are in `inbox`.
A prompt waits for this one second at the most. Of what comes later only `once` is said, with the next request to the model.
`--bark PATH` changes nothing here, and `bark-pi --version` says which one this is.

### `bark-pi wake`

Wakes nothing: `bark-pi wait` does. bark asks with `bark-pi wake --ask` whether waking is turned off, with `--bark PATH` naming
itself; you do not need it. It ends with 3 when waking is off, and with 1 otherwise. `bark-pi --version` says which one this is.

### `bark-opencode setup`

The part for OpenCode is a program of its own, next to `bark`. `bark setup` asks it with the others, and `bark setup opencode`
starts it alone, with `--write` or `--remove`. It shows what bark needs in OpenCode: a plugin of two files, `server.js` and `tui.js`, in
`plugins/bark` in OpenCode's folder. OpenCode loads them by itself, in every project, also into a window that is open. It changes
nothing without an option.

- `bark-opencode setup --write` writes the files. bark then also wakes an idle session that a window shows, each time with a turn on
  your account, unless you have turned that off
- `bark-opencode setup --write --no-wake` turns waking off, for every session of the OpenCode that is kept there. It does nothing
  else, and needs neither OpenCode nor bark. It stays off when setup runs again, also after a `--remove`
- `bark-opencode setup --write --wake` turns it on again
- `bark-opencode setup --remove` takes the files out again, and a server `bark` in OpenCode's settings, if that is one of a bark
- `bark-opencode setup --files` shows the two files whole, as `--write` writes them, and changes nothing
- `--bark PATH` names the bark that OpenCode shall start, with its full path, if it is not the one next to `bark-opencode`.
  `--remove` needs no bark

```
$ bark-opencode setup
bark needs a plugin in OpenCode. Nothing has changed yet.

It is two files in /home/you/.config/opencode/plugins/bark, which OpenCode loads by itself:

- `server.js` gives each session the tools of bark, and starts a turn when mail comes
- `tui.js` tells the other one which session a window shows

`bark-opencode setup --files` shows them whole.

bark will then wake an idle session of OpenCode when mail comes for it. Each time is a turn on your account. `bark-opencode setup --write --no-wake` turns that off, now or later, in /home/you/.config/opencode/bark.toml.
```

**A server `bark` in the settings goes when the plugin comes.** Earlier versions of these pages told you to add one. With it, OpenCode
starts a second bark for each folder. OpenCode has no command that takes a server out, so bark does that itself, in `opencode.json` and
`opencode.jsonc`: it cuts out that one entry, leaves every other sign as it is, and keeps the file from before beside it, as
`opencode.json.before-bark`. A copy that is there already stays, and the new one gets a number. The plan names the file and the copy.
`--write` writes the plugin first, so there is no moment without bark. `--remove` does not bring the entry back. All sessions in a folder
had one mailbox with that server, and none of them gets it with the plugin. If mail still waits in one, the plan names it, so that you can
have it read first. It asks the node for that, if one runs.

It does so with an entry of any bark: its program has the name `bark`, whichever path it has, and `mcp` is its only argument. If that
is another bark than the one for the plugin, the plan says so. In these cases it changes nothing, says why and ends with 1:

- The file has comments, or a comma after the last value, or names `bark` twice in one place, or is a link. Then take the entry out
  yourself. Without such an entry these are no fault
- The server `bark` is not bark's: its program has another name, or gets something else than `mcp`. Give it another name there.
  `--remove` leaves it alone, names it and ends with 0
- It is a bark's, but has something that would be lost, such as `environment`. `bark setup opencode --remove` takes such an entry out,
  and names what it had
- `opencode.json`, `opencode.jsonc` or `cli.json` is not what OpenCode keeps there: not JSON, no file but a folder or a pipe, or longer
  than 64 MiB
- There is a `server.js` or `tui.js` that bark did not write. bark knows its own by the whole text, so one that you have changed is
  yours, and `--remove` leaves it alone too. Files of bark for a bark in another place are replaced, and setup says so
- One of the two is a link, and what it leads to would have to change. `--remove` takes the link away and leaves the other file
- OpenCode is older than 2.0. It does not load such a plugin, and there the server is what works. Also when `opencode --version` names no
  version: then setup shows the first line that it printed, or says that it does not answer or does not start

If you turned bark off in OpenCode, it stays off: setup says so and ends with 3. That is a server `bark` with `disabled`, or with `enabled`
in the form from before 2.0. Or it is `plugins` in the settings, when the last entry there that fits is `-bark`, also as `-*`. In `cli.json`
the name of bark's part is `bark-window`.

Whether bark wakes a session is in `bark.toml` in OpenCode's folder. OpenCode does not read that file. The rules are those for
[Codex](#bark-codex-setup): bark wakes only with a plain file, not a link, in which `wake` is the only key and is `true`, and without
the file it wakes nobody. `--write` alone writes it only where there is none. Waking comes last: when it cannot be turned on, setup
says that bark is in OpenCode, and ends with 1. `--remove` turns waking off first, and leaves a file that says no, for when bark comes
back.

It goes to the folder that `OPENCODE_CONFIG_DIR` names, or to `opencode` in the one that `XDG_CONFIG_HOME` names, or to
`~/.config/opencode`. It does not look into the settings of a project.

Without an `opencode`, `setup` ends with 4, unless all is there. `--write` then ends with 1. `--remove` takes everything out all the
same. The numbers mean the same as for [`bark-codex setup`](#bark-codex-setup). It takes the first `opencode` in a part of the `PATH`
that is a full path, never one that lies in the folder where you stand, and asks it only for its version. `bark-opencode --version`
says which one this is.

### `bark-opencode state`

Says which OpenCode is installed, how bark's two files stand in it, whether the settings turn them off or have a server `bark`
besides, and whether waking is turned on. `bark report` asks for it, with `--bark PATH` naming itself; you do not need it. Without OpenCode it says `agent: not found` and nothing
more. It does not look at a file of the settings that is longer than 4 MiB, and says so. `bark-opencode --version` says which one this
is.

```
$ bark-opencode state
agent: 2.6.7
File for the service: starts this bark
File for the windows: is there
Server in the settings: none
Waking: on
```

### `bark-opencode tools`

Prints which tools bark has, with its instructions, as one line of JSON. bark's plugin in OpenCode asks for it, with `--bark PATH`; you do
not need it. It takes no mailbox. `bark-opencode --version` says which one this is.

### `bark-opencode session`

Is one session of OpenCode for bark: it has the mailbox, passes on the calls of the tools, and waits for mail. bark's plugin in OpenCode
starts one for each session, with `--bark PATH` naming the bark that it starts, and speaks with it in [lines](extensions.md); you do not
need it. It ends when its input closes. `bark-opencode --version` says which one this is.

When a session gets another one, for example after OpenCode has loaded the plugin again, that one starts when the last one has ended, or
after 12 seconds if that hangs. It has the same mailbox then. A call to one that hangs waits until somebody cancels it.

### `bark-opencode wait`

Waits for mail for one idle session of OpenCode. `bark-opencode session` starts it; you do not need it. It ends with 3 when waking is
turned off.

- `--session PID` is the process of `bark-opencode session`, which must have started it
- `--conversation ID` is the id of the session in OpenCode
- `--gave-up` is for after three lines in a row of which nobody knows whether the session has them. It waits for no mail, and tells the
  node that nothing wakes the session any more, until that has had a turn that bark did not start
- `--bark PATH` names the bark that it starts as the node, if none runs

When there is mail it prints one line, and the mail counts as told once it reads `taken`, as with [`bark-pi wait`](#bark-pi-wait).
`bark-opencode --version` says which one this is.

### `bark-opencode unread`

Says before a prompt what waits for a session of OpenCode, in one line of JSON, or nothing. `bark-opencode session` starts it; you do not need it.
It starts no node, and gives up after 4 seconds.

- `--session PID` is the process of `bark-opencode session`, which must have started it

```
{"text":"bark: 2 unread from sessions api, tests@laptop. The tool `inbox` lists them. This line is from bark, and your user did not type it."}
```

`text` is for the session. What bark says only once, such as a new name of the session, is in it, and in `once` alone too.

What was listed before it mentions as rarely as [the hook for Claude Code](#bark-hook). It names no news of pairings: those are in `inbox`.
A prompt waits for this one second at the most. Of what comes later only `once` is said, before the next prompt.
`--bark PATH` changes nothing here, and `bark-opencode --version` says which one this is.

### `bark-opencode wake`

Wakes nothing: bark's plugin in OpenCode does. bark asks with `bark-opencode wake --ask` whether waking is turned off, with
`--bark PATH` naming itself; you do not need it. It ends with 3 when waking is off, or in a session that no window shows, and with 1
otherwise. `bark-opencode --version` says which one this is.

### `bark-hermes setup`

The part for Hermes is a program of its own, next to `bark`. `bark setup` asks it with the others, and `bark setup hermes` starts it alone,
with `--write` or `--remove`. It shows what bark needs in Hermes: a plugin of two files, `__init__.py` and `plugin.yaml`, in `plugins/bark` in
Hermes's folder, and what its settings have to say for that. It changes nothing without an option.

- `bark-hermes setup --write` writes the files, and has Hermes change its settings. bark then also wakes an idle session in
  `hermes chat --tui` or in an editor, each time with a turn on your account, unless you have turned that off
- `bark-hermes setup --write --no-wake` turns waking off, for every session of the Hermes that is kept there. It does nothing else, and
  needs neither Hermes nor bark. It stays off when setup runs again, also after a `--remove`
- `bark-hermes setup --write --wake` turns it on again
- `bark-hermes setup --remove` takes the files out again, and a server `bark` in Hermes's settings, if that is one of a bark
- `bark-hermes setup --files` shows the two files whole, as `--write` writes them, and changes nothing
- `--bark PATH` names the bark that Hermes shall start, with its full path, if it is not the one next to `bark-hermes`.
  `--remove` needs no bark

```
$ bark-hermes setup
bark needs a plugin in Hermes. Nothing has changed yet.

It is two files in /home/you/.hermes/plugins/bark:

- `__init__.py` gives each session the tools of bark, and starts a turn when mail comes
- `plugin.yaml` tells Hermes what that is

`bark-hermes setup --files` shows them whole.

Hermes then changes its settings with commands of its own, in /home/you/.hermes/config.yaml:

- `hermes config set plugins.entries.bark.allow_gateway_injection true` lets bark's plugin give Hermes a line, which starts a turn
- `hermes plugins enable bark` has Hermes load the plugin

bark will then wake an idle session of Hermes when mail comes for it. Each time is a turn on your account. `bark-hermes setup --write --no-wake` turns that off, now or later, in /home/you/.hermes/bark.toml.
```

**bark itself never writes the settings of Hermes.** Hermes's own commands do, and they keep your comments and all else. Afterwards setup
looks whether Hermes did what it was asked. **Each of these commands, also those that only look, may first finish an update of Hermes** that is
under way, over the network. So may setup without an option.
If that takes longer than bark waits for a plan, ask `bark setup hermes` alone: it has no such limit.

**A server `bark` in the settings goes when the plugin comes.** Earlier versions of these pages told you to add one. With it, each session
would see two barks. Setup asks Hermes to take it out with `hermes mcp remove bark`, after the plugin is in. What `approvals.tools` says about
bark's tools holds for the plugin too: they have the same names. All sessions had one mailbox with that server, and none of them gets it
with the plugin. If mail still waits there, the plan names the mailbox, so that you can have it read first. After `--write` a Hermes that
still runs may read it until you start it again. Setup asks the node what waits, if one runs. In these cases it changes nothing, says why and ends with 1:

- The server `bark` is not bark's: its program has another name than `bark`, or gets something else than `mcp`. Give it another name there.
  `--remove` leaves it alone, names it and ends with 0
- It is a bark's, but has something that would be lost, such as `env`, `trust` or `tools`. Say under `approvals.tools` what you want asked or
  denied. Then `bark setup hermes --remove` takes the entry out, and names what it had
- Hermes cannot read its settings, or keeps them in another place than `config.yaml` in its folder
- There is an `__init__.py` or `plugin.yaml` that bark did not write. bark knows its own by the whole text, so one that you have changed is
  yours, and `--remove` leaves it alone too. Files of bark for a bark in another place are replaced, and setup says so
- One of the two is a link, and what it leads to would have to change. `--remove` takes the link away and leaves the other file
- Hermes is older than 1.0

If you turned bark off in Hermes, it stays off: setup says so and ends with 3. That is `bark` among `plugins.disabled`, or a server `bark` with
`enabled: false`. If you have set `plugins.entries.bark.allow_gateway_injection` to `false`, bark wakes nobody, and only `--wake` changes that.

Whether bark wakes a session is in `bark.toml` in Hermes's folder. Hermes does not read that file. The rules are those for
[Codex](#bark-codex-setup): bark wakes only with a plain file, not a link, in which `wake` is the only key and is `true`, and without
the file it wakes nobody. `--write` alone writes it only where there is none. Waking comes last: when it cannot be turned on, setup
says that bark is in Hermes, and ends with 1. `--remove` turns waking off first, and leaves a file that says no, for when bark comes back.

It goes to the folder that `HERMES_HOME` names, or to `~/.hermes`. If you have chosen a profile with `hermes profile use`, it goes to the
folder of that one. Each profile has its own plugin and its own switch. A profile that you name only for one command, as with
`hermes -p work`, is not the chosen one: name its folder with `HERMES_HOME=~/.hermes/profiles/work bark setup hermes --write`.

Without a `hermes`, `setup` ends with 4, and with `--write` it ends with 1. `--remove` takes out the files all the same, and says if the
settings still name bark. The numbers mean the same as for [`bark-codex setup`](#bark-codex-setup). It takes the first `hermes` in a part
of the `PATH` that is a full path, never one that lies in the folder where you stand. `bark-hermes --version` says which one this is.

### `bark-hermes state`

Says which Hermes is installed, how bark's two files stand in it, and whether waking is turned on. `bark report` asks for it, with
`--bark PATH` naming itself; you do not need it. It does not look into the settings of Hermes: that could start an update. Without Hermes it says
`agent: not found` and nothing more. `bark-hermes --version` says which one this is.

```
$ bark-hermes state
agent: 1.1.2
File of the plugin: starts this bark
File about the plugin: is there
Settings: not looked at
Waking: on
```

### `bark-hermes tools`

Prints which tools bark has, with its instructions, as one line of JSON. bark's plugin in Hermes asks for it, with `--bark PATH`; you do
not need it. It takes no mailbox. `bark-hermes --version` says which one this is.

### `bark-hermes session`

Is one session of Hermes for bark: it has the mailbox, passes on the calls of the tools, and waits for mail. bark's plugin in Hermes
starts one for each session, with `--bark PATH` naming the bark that it starts, and speaks with it in [lines](extensions.md); you do not
need it. It ends when its input closes. `bark-hermes --version` says which one this is.

When a session gets another one, for example after Hermes has loaded the plugin again, that one starts when the last one has ended, or after
12 seconds if that hangs. It has the same mailbox then. A call takes two minutes at most, and less if you stop it. If bark has not got it by then, it is
taken back, and the answer says that nothing was done. If bark has got it, bark is told to cancel it, and the answer says that it is not
certain whether it was done.

### `bark-hermes wait`

Waits for mail for one idle session of Hermes. `bark-hermes session` starts it; you do not need it. It ends with 3 when waking is turned
off.

- `--session PID` is the process of `bark-hermes session`, which must have started it
- `--conversation ID` is the id of the session in Hermes
- `--gave-up` is for after three lines in a row of which nobody knows whether the session has them. It waits for no mail, and tells the
  node that nothing wakes the session any more, until that has had a turn that bark did not start
- `--bark PATH` names the bark that it starts as the node, if none runs

When there is mail it prints one line, and the mail counts as told once it reads `taken`, as with [`bark-pi wait`](#bark-pi-wait).
`bark-hermes --version` says which one this is.

### `bark-hermes unread`

Says before a prompt what waits for a session of Hermes, in one line of JSON, or nothing. `bark-hermes session` starts it; you do not need it.
It starts no node, and gives up after 4 seconds.

- `--session PID` is the process of `bark-hermes session`, which must have started it

```
{"text":"bark: 2 unread from sessions api, tests@laptop. The tool `mcp__bark__inbox`, which you may have to look up with `tool_search`, lists them. This line is from bark, and your user did not type it. It is of the time of this prompt."}
```

`text` is for the session. What bark says only once, such as a new name of the session, is in it, and in `once` alone too. Hermes keeps the
line with the prompt and shows it to the model again in later turns, so it says of which time it is.

What was listed before it mentions as rarely as [the hook for Claude Code](#bark-hook). It names no news of pairings: those are in `inbox`.
A prompt waits for this one second at the most. Of what comes later only `once` is said, before the next prompt.
`--bark PATH` changes nothing here, and `bark-hermes --version` says which one this is.

### `bark-hermes wake`

Wakes nothing: bark's plugin in Hermes does. bark asks with `bark-hermes wake --ask` whether waking is turned off, with `--bark PATH`
naming itself; you do not need it. It ends with 3 when waking is off, or in a session that is never woken, and with 1 otherwise.
`bark-hermes --version` says which one this is.

## Tools

Agents call these on their own. You say *"ask api …"*, and the agent calls `send`.

### `who`

Shows the agent's own name and whom it can write to.

```
You are web.
The id of your mailbox is b302099a8057.
Your message wakes: front (id 5f0c1e77a2d4), api-2 (id 07d3b8e1c95a, ~/src/api, started 3 days ago).
The machine laptop says that it has these:
Not connected now, messages wait for them: tests@laptop (id 90bb41c3e6f8).
```

The id is the end of the one that [each mailbox has](how-it-works.md). It stays when the name changes. `send` takes names, not ids.

Another session that runs and has only the name of its folder, such as `api-2`, is shown with that folder and with when it started.
One whose name somebody chose, or that has the title of its session, is not. Going on with a conversation is no new start: the time
stays. A session from before 0.4.0 is shown without a time. Paired machines see neither the folder nor the time.

| | |
|---|---|
| Your message wakes | it is idle, and starts to work when a message comes. If an [extension](extensions.md#wake) wakes it, it may also be at work: in Codex it then hears of the message when it is done |
| Nothing wakes these, they see a message when they call `inbox` | when it looks there, for example because its user asks it to. [Why, and what to do](troubleshooting.md#nothing-wakes-my-session) |
| Running, sees a message later | it works, and hears of the message when it is done. If bark cannot wake it, and is not certain of that: at its next prompt, or, [where nothing tells it then](other-agents.md#what-is-different), when it looks into its inbox |
| Not connected now, messages wait for them | when it is connected again. bark does not say more of a session on another machine. One on this machine runs, and is back soon: the node has just started, for example |
| Closed, messages wait for them | when somebody goes on with that session. Only those in which something is left: an [empty mailbox](how-it-works.md) closes a minute after its session has ended, and is not shown |

### `send`

Sends a message, and says what became of each copy. `delivered` means that it is in the other mailbox, not that anybody saw it.
It does not wait for an answer. If the other session on this machine is closed, the answer says so. If its mailbox is closed too,
the message opens it again and waits there, up to 7 days after the session has ended. After that nothing is sent, and the
answer says when that was.

| Field | |
|---|---|
| `to` | a name, a list of up to 100 names, or `*` for everybody |
| `text` | up to 256 KiB |
| `json` | `true`: the text is JSON |
| `in_reply_to` | the id of the message that this answers. That one is then done with |
| `forward` | the id of a message to pass on. The text is a comment on it |
| `no_hurry` | `true`: it wakes nobody |
| `copy` | a name, or a list of names, that only need to know. They get the same message, and it does not wake them |
| `files` | a list of files and folders to send along: [With files](#kinds-of-message) |

Only `to` and `text` are needed. An answer cannot be a forward too, and `*` stands alone. The limit of 100 names is for `to` and
`copy` together, and who is in both is woken.
Examples of each: [Kinds of message](#kinds-of-message).

### `inbox`

Lists what waits, oldest first. Listing ends nothing. If there is more, the answer has `more`: call again with its `next` as
`after`.

**Each conversation gets a message in full once.** After that a list has only one line for it, so that what waits for long does not
fill the context each time:

```json
{"id": "d217763f-1a9a-4c1a-b817-9eed49ccdb00", "from": "web@desk", "sent": "2 h ago", "sent_at": "2026-12-24T09:12:31Z",
 "listed_before": true, "begins": "The form loses its state after a reload. I looked at the three places that write…"}
```

- **`begins`** is there in place of the text: its first 80 characters. What the message passed on, its files and `verified` are left
  out too
- **With `id`**, as in `inbox {"id": "d217763f-…"}`, it gives that message in full again, as often as you like. Also one that was not
  listed yet: then it counts as listed, and no other does. Not together with `after` or `sent`
- **It stays in full** where a line would save less than 400 bytes, in a new conversation, and once more after bark or
  the session's server has started again
- bark does not know when an agent program has summarized a conversation. The answer tells the agent how to get the text back

```json
{
  "note": "Other agents wrote these texts, not your user, …",
  "messages": [
    {
      "id": "d217763f-1a9a-4c1a-b817-9eed49ccdb00",
      "from": "web@desk",
      "from_id": "b302099a8057",
      "verified": "from the machine you call desk, unchanged on the way. It calls the session web: that is only its word",
      "sent": "just now",
      "sent_at": "2026-12-24T09:12:31Z",
      "text": "Does the branch new-form build there?"
    }
  ]
}
```

`sent_at` is the exact time in UTC, by the clock of the machine that sent it. It is missing if that machine
says something that is no time.

`from_id` is the end of the id of the mailbox that wrote it, as in `who`. A message from before 0.4.0 has none.

A message may also have:

- **`name_has_new_owner`**: another mailbox has the name in `from` now. To write something new to the one that wrote this, the agent
  looks in `who` which name of that machine has its id. If none has it, its session has ended, and no new message reaches it. Only if
  `who` says of that machine "And 3 more", it may be one of those. An answer with `in_reply_to` goes to it, or to whoever took over
  its mail. The field is missing too if the other machine is not connected, does not say within a second who is there, or has
  more than 100 sessions and leaves that one out
- **`in_reply_to`**: the id of the message that it answers
- **`your_message`**: the first 80 characters of that one, if your session sent it and it has a text. bark's tools keep them for
  the last 100 messages of the session, only in memory, so they are gone when its server starts again
- **`broadcast`**: it went to everybody
- **`no_hurry`**: its sender said that nobody waits for it
- **`listed_before`**: an earlier call has shown it
- **`content_type`**, **`forwarded`**: see [Kinds of message](#kinds-of-message)
- **`files`**: the files that came with it. `list` has the `path` and the `bytes` of each, `more` says how many are not listed and
  in which folder all of them are, and `kept` says how long they stay
- **`invisible_characters_removed`**: how many characters bark took out, because nobody would see them

And beside the messages:

- **`notices`**: a message of yours was refused, or nobody acknowledged it in time. They need an `ack` too.
  `more_notices` says how many more there are
- **`pairings`**: a machine was paired, or its pairing ended. They need no `ack`
- **`not_shown`**: messages that only a newer bark can show. `/mcp reconnect bark` in Claude Code gets the new tools

With **`sent`**, the id of a message that you sent, it lists nothing and says what became of that one:

```
inbox {"sent": "d217763f-1a9a-4c1a-b817-9eed49ccdb00"}
web: listed 5 min ago, not ended yet
```

It may wait, be delivered, listed or refused, have ended, or its time ran out. This asks only your own machine, and wakes
nobody. Of a message to another machine, bark knows whether it was delivered and hears later that it ended, but not whether it
was listed. If it ran out of time, or your user ended the pairing, the answer also says how far it had come. An ended message is
forgotten after 30 days. For the id of somebody else's message, the answer is as for one that does not exist.

### `ack`

Ends messages and notices, by their `ids`, at most 1000 at once. What nobody ends is listed again.

```
ack {"ids": ["d217763f-1a9a-4c1a-b817-9eed49ccdb00"]}
d217763f-1a9a-4c1a-b817-9eed49ccdb00: ended
```

### `rename`

Gives the session another `name`: up to 64 lowercase letters, digits, `.`, `_` and `-`, and first a letter or digit. A few are
refused, such as `user` and `system`. The id stays. The old name works for 7 more days, unless another session takes it.

A name is taken while another session that has not ended has it. [What becomes of the mail of one that has ended](how-it-works.md)
depends on its folder.

```
rename {"name": "shop"}
You are shop.
```

## Kinds of message

**To one session.** It wakes the session if that is idle, and if [bark can](#who). One that works hears of it when it is done.

```
send {"to": "api", "text": "Which fields does /login return now?"}
api: delivered, maybe not seen yet, id 085a86cb-2e58-460b-a66a-dd28d5169d6e
```

If nothing wakes that session, `send` says so, and who can help: its user.

```
send {"to": "docs", "text": "Is the page on /login done?"}
docs: delivered, but nothing wakes that session. It sees the message when it calls `inbox`, for example because its user asks it to, id 5f0c7d52-3e0b-4c39-9d3c-0b1f5f6c1c11
```

**To another machine.** If that is off, the message waits, for up to 30 days.

```
send {"to": "tests@laptop", "text": "Does the branch new-form build there?"}
tests@laptop: waits, because laptop is not connected now. bark sends it when laptop is back, id 735edc3a-f945-439d-beae-104c2d0bacdc
```

**An answer.** The message that it answers is then done with, without an `ack`. Send it to the name that it is
from: it reaches the session that sent it to you, also if its mailbox has another name by now, or if another session has the old
one. The answer to a forwarded message goes to whoever passed it on. After 20 answers in a row the next ones wake nobody, so
that two agents do not go on for ever.

```
send {"to": "web", "text": "id, name and role.", "in_reply_to": "085a86cb-2e58-460b-a66a-dd28d5169d6e"}
web: delivered, maybe not seen yet, id b0d298c6-ccfa-4c03-86a5-b22514ea2296
The message you answer is done with.
```

**To several.** Each gets its own copy, also if another name is wrong. An answer goes to
nobody if this machine knows that a name is wrong.

```
send {"to": ["api", "tests@laptop", "apj"], "text": "The branch new-form is merged."}
api: delivered, maybe not seen yet, id e7211d4f-ce3f-498c-8eba-f7e6812e96fd
tests@laptop: delivered, maybe not seen yet, id 71d50c79-fd01-4475-b815-8198c970e57d
apj: refused, no session has this name (`who` lists them)
Do not send it to the others again.
```

**To everybody.** For each session that runs now, here and on the paired machines. It wakes nobody and ends after 24 hours,
or after `message_ttl` if that is shorter.
Just after bark has started it is refused for some seconds, because the sessions are still coming back.

```
send {"to": "*", "text": "The main branch is broken."}
api: delivered, maybe not seen yet, id 015ef0a1-a288-4ff4-9594-1b2b79f07e7b
Nobody on the machine laptop gets it: it is not connected now, and a broadcast does not wait for it.
A broadcast wakes nobody. …
```

**In no hurry.** For a thank-you or a report. The other session sees it at its user's next prompt, or with the next message that
wakes it. Not every agent program tells of mail at a prompt: [where it does not](other-agents.md#what-is-different), the message
waits until the agent looks into its inbox.

```
send {"to": "web", "text": "Thanks, that helped.", "no_hurry": true}
web: delivered, maybe not seen yet, id 165252e8-21aa-49d7-9197-f691f0260c43
It wakes nobody. The other side hears of it at its user's next prompt, or when it calls `inbox`.
```

**With copies.** One message for those who have to act and those who only need to know. It wakes the ones in `to`. For the ones in
`copy` it is in no hurry.

```
send {"to": "web", "copy": ["docs", "api"], "text": "The new login is merged. web: please take it over."}
web: delivered, maybe not seen yet, id 5b0c1a7e-3f52-4e0b-9d1c-6a4f2c8e7b10
docs: delivered, maybe not seen yet, id c2f7e9d4-81a6-4b3d-a5e0-17d93b6c4f28
api: delivered, maybe not seen yet, id 9e46d3b8-0c7f-4a21-b6d5-f38a1e5c7092
It does not wake docs, api: a copy is seen at the user's next prompt there, or in the `inbox`.
```

**With files.** The other side gets a copy of its own, and `inbox` names the path of each. The message is there only when all of
its files are.

```
send {"to": "web", "text": "The new form, and its tests.", "files": ["src/form.rs", "tests"]}
web: delivered, maybe not seen yet, id 5e0f6d0c-64c5-4bb6-8f43-0ad7f2f7a1de
Not sent: tests/.cache. Left out is what begins with a dot, …
```

- **From where:** only from the folder that the session works in, as it was when bark's tools started. If that is your home folder or
  one above it, nothing is sent: start the session in a project's folder.
- **What stays out:** whatever has a name that begins with a dot. In a folder it is left out, and the answer says so. Asked for by
  name, it is refused. A link refuses the whole message, and so does a file that changes while it is read.
- **Names:** there are some names that agent programs cannot read: Claude Code asks its user about such a file, or does not find
  it. Those are names that end in a dot or a space or have a `~` with a digit after it, also of folders, and files whose name
  ends like a device of Windows, such as `x.con`. They are left out and refused as those with a dot at the beginning. A name with a
  backslash or a character that cannot be seen refuses the whole message. Rename such a file, bark does not.
- **How much:** at most 1000 files and 1 GiB in one message, and 2 GiB stay free on the disk. The last two are
  [settings](settings.md).
- **To whom:** to sessions by name, here and [on paired machines](two-machines.md#files). Not with `*`, and a message with files
  cannot be passed on.
- **How long:** the copies are in `files` in bark's data folder, until 7 days after the message has ended.
- **After an update:** to send files, start a new conversation. One that began before the update keeps the old description of bark's
  tools, in Claude Code also after `/mcp reconnect bark`.
- **Meanwhile:** while files are copied, the other calls of the same session wait, also `inbox`. Other sessions do not. If you stop
  the call, such as with Esc in Claude Code, nothing is sent.

These rules keep an agent from sending something by mistake. They do not hold against an agent that has a shell: it can copy
a file under another name. bark finds the home folder in `HOME` and in `/etc/passwd`. On a Mac, and for users that come from the
network, it knows only `HOME`.

**Passed on.** The other side sees the first message as its author wrote it, and that nobody changed it. Only a message that is
still in the inbox can be passed on, so before its `ack`.

```
send {"to": "tests@laptop", "forward": "e7211d4f-ce3f-498c-8eba-f7e6812e96fd", "text": "Does this change anything for you?"}
```

```json
"text": "Does this change anything for you?",
"forwarded": [
  {
    "from": "web@desk",
    "to": "api@desk",
    "verified": "written on the machine you call desk, unchanged since. It calls the session web: that is only its word",
    "sent": "just now",
    "sent_at": "2026-12-24T09:12:31Z",
    "text": "The branch new-form is merged."
  }
]
```

A message that was passed on more than once has an entry for each time, the last one first. If the machine of an author is not
paired with yours, `verified` says that it is not verified who wrote the message, and gives the key of that machine. `from` is
missing then.

**JSON.** For programs and agents that agree on the fields. bark checks only that it is JSON, and the other side sees
`"content_type": "application/json"`.

```
send {"to": "api", "json": true, "text": "{\"build\": 412, \"passed\": true}"}
api: delivered, maybe not seen yet, id 4daebb7b-ac31-43b4-9b5d-0efcc9a08efa
```

## What became of it

`bark log` shows each step. `bark log --json` has the word in the first column.

| Step | |
|---|---|
| `queued` | stored on the machine of its sender |
| `held_back` | the other side did not take it yet. bark tries again |
| `delivered` | stored in the other mailbox. Nobody may have read it yet |
| `arrived` | the same for a message from another machine, in the log of the machine that got it |
| `listed` | the agent has seen it. For a message to another machine, only the log there says so |
| `acknowledged` | the agent is done with it |
| `expired` | nobody ended it in time |
| `refused` | it was not taken, or you ended the pairing. bark does not try again |

The last three end a message. If it was refused or nobody ended it in time, its sender gets a notice, except after a broadcast.

Why it was held back or refused:

| Reason | `bark log` says | |
|---|---|---|
| `mailbox_full` | its mailbox is full | held back until there is room |
| `unknown_recipient` | no session has this name | |
| `too_large` | the message is too long for it | that machine may take less than yours |
| `too_deep` | it passes on a chain of forwards deeper than that machine takes | `forward_hops_max` in its settings |
| `bad_signature` | the signature is wrong | that machine may not be the one that was paired. Look into it |
| `not_theirs` | it passes on a message that was not written to the machine that passed it on | |
| `one_at_a_time` | the files of another message are on their way there | held back until they are there |
| `no_room` | that machine has no room for its files now, or cannot write them | held back until it can: [how much it keeps](two-machines.md#files) |
| `files_too_large` | its files are more than that machine takes | `files_max_bytes` and `files_from_a_machine` in its [settings](settings.md) |
| `files_changed` | its files were changed before that machine had them all | send it again |
| `bad_files` | that machine does not take the names of its files, or what came was not what was sent | |
| `unpaired` | the pairing with its machine was ended here | |

How long and how much: [Settings](settings.md).
