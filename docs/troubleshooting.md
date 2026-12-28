# When something is wrong

- `bark status` says which version runs, and shows the mailboxes, what is queued and why, and where the node writes its log.
- `bark peers` shows whether the other machines are connected, and if not, why.
- An agent hears nothing? It must have started after `bark setup --write`.
- "The node did not answer in 5 seconds" does not mean that it is broken. It runs, and bark says "the node is not running" when it
  does not. While the disk is slow, for example during a big build, the node can be silent for some seconds. Try again: no
  message is lost by that, and a restart does not make the disk faster. bark cannot tell a slow node from one that hangs. If
  yours stays silent for minutes on a computer that has nothing to do, run `bark restart`.
- `bark test web` wakes the idle session `web` on this machine, without a message. That session then says in its own terminal that
  the test arrived. If it cannot be woken, bark says why.

## Nothing wakes my session

`bark status` says `running, nothing wakes it`, `who` says it to other sessions, and `send` to whoever writes to it. A session of
Claude Code hears it from `who` too. No message is lost: the session sees them when it calls `inbox`, so tell it to look there.

**In Claude Code**, hooks wake a session. bark says this when its server has run there for a minute and no hook of bark has
reported. Likely causes, and what to do:

- **It was opened before `bark setup --write`**, or the hooks are not there: `bark setup claude` says what is missing. Then start
  the session again.
- **Hooks are turned off**, for example with `disableAllHooks` in the settings of Claude Code. `bark setup claude` says so.

The mark goes away by itself as soon as a hook reports.

bark wakes Claude Code only in a terminal. In an editor, or in another program that uses Claude, bark says at once that nothing wakes
the session, as soon as that has called a tool of bark for the first time. There this mark stays, and the agent hears from
`who`, and once from `send`, that no message is announced to it.

**In pi**, bark's file there starts something that waits for mail. bark says this at once when you turned waking off with
`bark-pi setup --write --no-wake`, as soon as the session has called a tool of bark for the first time. The mark goes away when
waking is on again and the window waits: after `/reload`, or when its next turn has ended. bark also says it when that something
has not reported for a minute, for example because `bark-pi` is not there any more: `bark setup pi` says what is missing.

bark also stops waking a window of pi after three turns in a row for which it got no word that pi has the line, because each one costs
a turn, and it says so here. New mail does not wake the window then either. A prompt that you send there begins anew, and so does
`/new` or `/reload`. The log of the node, which `bark status` names, may say what is wrong.

**In OpenCode**, bark's plugin there wakes the session that a window shows. bark says this at once of a session that no window shows. When you
turned waking off with `bark-opencode setup --write --no-wake`, it says so of each session as soon as that has called a tool of bark for the
first time. The mark goes away when a window shows the session, or when waking is on again and the next turn has ended.

And it says so when it has given up: three times in a row it gave the session a line, and does not know whether that has it. Each time
would cost a turn. The next turn that you start begins it anew, but not one in the minute after the third line: then it is the turn after
that. OpenCode does not say who began a turn, so one that another plugin began counts too.

**In Hermes** it is the same, with `bark-hermes setup --write --no-wake`. bark also says it of each session in plain `hermes chat`: that
shows nothing of a turn that bark starts, so bark starts none there.

If it says so of all sessions of Hermes, also in `hermes chat --tui` and with waking on, bark's plugin may not see there that a turn begins, for
example because an update of Hermes has changed something inside it. Then nothing wakes them, but bark's tools work. `hermes logs errors`
then has a line that begins with `Hook 'pre_llm_call' callback turn_begins (plugin 'bark') raised`. `bark report` helps us to mend it.

**In any other agent program**, the extension for it wakes a session. bark says this when there is no extension, when it does
not wake sessions, or when you turned that off: as soon as the session has called a tool of bark for the first time.

Where bark is not certain, it says only `running`:

- in the first minute, and in another agent program before the session has called a tool of bark
- for a session of an older bark or of a program that it does not know, and for `claude -p`
- for a session of Claude Code that is older than bark's node, which is what keeps the messages: its hooks may have reported to
  the node before. That is so for each session that was open when the node started again, as after an update, and for one that
  started the node itself. A session that you start afterwards is marked if nothing wakes it
- for a window of pi in which waking was on and was turned off later. After `/new` or `/reload`, bark knows it
- for a session of OpenCode or Hermes in which waking was on and was turned off later, or that no window shows any more. One that is idle just
  then is even said to be woken, until its next turn or message
- for a session of pi that has bark's server from `mcp.json` and not from bark's file, while waking is on. Nothing wakes it:
  `bark setup pi` says what to do
- for a session on another machine, in `who` and `send`: look at `bark status` there

## Report a bug

`bark report` writes a file into the folder that you are in. It works without a node too. bark sends it nowhere: read it, and send
it yourself.

- **In it:** the versions of bark and the system, the settings, how the node stands, what became of the newest 50 messages and
  when, how long they are, and the end of the log. And for each program `bark-<agent>` that lies next to bark, such as
  `bark-claude`: its version, the version of its agent program, and whether bark is in that program as it should be.
- **Which programs it starts:** only those next to bark whose name is `bark-` and small letters or digits, also in several
  parts with one `-` between them, such as `bark-my-agent`. Each is first asked
  for its version, with `--version` and nothing else. A program that does not answer as a part of bark is asked nothing more,
  and the report says `not an extension of bark`. A file that everybody can write is not started. The name of a file
  is shown as `bark-***` if one of its parts is a word that bark does not know, or a number.
- **Never in it:** the text of a message, a key, an address, or the name of a session, a machine or a folder. They have numbers,
  such as `session-1`. In the log and in errors only words stay that bark knows, and `***` stands for each other one.
- **What it still tells:** how many sessions and machines you have, when they wrote to each other, and how long each message is.
