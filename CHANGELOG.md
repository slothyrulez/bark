# Changelog

bark follows [semantic versioning](https://semver.org). Before 1.0, a minor release brings features and may change what you set
up: the configuration, the database, the hooks, or the link between machines. A patch release only fixes.

If a release changes the link, it says so at the top. Then update all paired machines together: until then, messages between them
wait.

## Not released yet

**The link between machines changes.** Update all paired machines one right after the other. Until then messages between them wait.

**Sessions that are open during the update need the new tools before they can read new messages:** run `/mcp reconnect bark` in
each window of Claude Code, and start the sessions of other agent programs again. Until then `inbox` says there that only a
newer version can show a message. What waited before the update stays readable, and nothing is lost.

- **A mailbox has an id, and each message says from which one it came.** A name can go from one session to another. Now an agent sees
  whether an older message with that name is from the same one: `who` and `inbox` show the id, and `inbox` says when the name on a
  message belongs to somebody else by now. [More](docs/how-it-works.md)
- **`who` tells sessions of one folder apart.** Next to a name that only comes from the folder, such as `api-2`, it shows that folder and when
  the session started. Only for sessions that run on the same machine: paired machines see neither.
  [More](docs/reference.md#who)
- **`rename` gets a name at once that no session has any more.** Before, a name stayed taken for 7 days after its session had another
  one, and as long as a message from it waited. A session of another folder can now take the name of an ended one too. It gets only the
  name: the mail stays where it is
- **An answer no longer goes to another session with the name of the one that asked** when the mailbox of that one is gone. Nobody gets
  it then, and the one who answers hears so
- New messages have ids that begin with the time at which they were written (UUID version 7). Messages with the ids of before still work
- **A message can take files and folders along:** `send` has a new field, `files`, and `inbox` names the path of each copy. Only from
  the folder that the session works in, and nothing whose name begins with a dot: [the rules](docs/reference.md#kinds-of-message).
  **To send files, start a new conversation:** one that began before the update keeps the old description of bark's tools. A
  session that was open during the update says of a message with files that it needs newer tools: run `/mcp reconnect bark` there
- **Files go to paired machines too.** They are read when the other machine fetches them, so leave them as they are until the message is
  delivered. After a break it goes on with what is missing: [how](docs/two-machines.md#files). A new setting, `files_from_a_machine`,
  limits what is kept from one machine, 4 GiB if you do not say
- **Sessions of Claude Code and Antigravity may read the files that other agents send them, without asking you, once you say yes to one
  rule.** Run `bark setup` to see it and `bark setup --write` to add it. Without it a session stops at a question when it gets a file,
  also one that the message has just woken, and `bark status` says so. The rule is for the one folder in which received files lie. It
  allows no writing, and `bark setup --remove` takes it out again. If that folder is a link, there is no rule. Start open
  windows of Antigravity again afterwards
- **`bark setup` puts bark into OpenCode,** as a plugin of two files. Each session has a mailbox of its own now, and gets it back when you
  go on with it. Before, all sessions in one folder shared one. Setup takes out the server that these pages told you to add, and keeps
  the file from before. **If you added that server, have OpenCode read its bark inbox in each folder before you run setup:** nobody sees
  any more what still waits in the shared mailbox. That one stays in `who` until OpenCode's service has ended
- **bark wakes an idle session of OpenCode** that a window shows, when mail comes for it. Each time is a turn on your account.
  `bark-opencode setup --write --no-wake` turns that off, also before you add bark.
- **In OpenCode bark says before each prompt what waits,** as in Claude Code: what is unread, and what the agent has listed and not
  acknowledged. So a session hears of its mail also when waking is turned off, and of a message that wakes nobody. No turn starts for it
- **`bark setup` puts bark into Hermes,** as a plugin of two files. Each session has a mailbox of its own now, and gets it back when you go
  on with it. Before, all sessions shared one. Setup has Hermes take out the server that these pages told you to add. **If you added it,
  have Hermes read its bark inbox before you run setup:** nobody sees any more what still waits in the shared mailbox
- **bark wakes an idle session of Hermes** in `hermes chat --tui` and in an editor, when mail comes for it. Each time is a turn on your
  account. `bark-hermes setup --write --no-wake` turns that off, also before you add bark
- **In Hermes bark says before each prompt what waits,** as in Claude Code: what is unread, and what the agent has listed and not
  acknowledged. So a session hears of its mail also when waking is turned off, and in plain `hermes chat`. No turn starts for it
- **One message can wake some sessions and only tell the others:** `send` has a new field, `copy`, for the names of those who only need
  to know. They get the same message, and it does not wake them: they see it as
  [one that is in no hurry](docs/reference.md#kinds-of-message). Start a new conversation to use it: one that began before the update
  keeps the old description of `send`
- **`inbox` gives a message in full once for each conversation.** While it waits, later lists have one line for it, with the first 80
  characters. `inbox` with its `id` gives it in full again. Short messages stay as they were. A session that was open during the
  update gets all in full, as before, until its tools are new. A conversation that began before the update
  keeps the old description of `inbox`, without the field `id`. It works there too, and the list says so
- **In pi, the model reads what bark says about its tools**, as in Claude Code and Codex. pi shows it only the tools of a server. Run
  `bark setup pi --write` once more, and `/reload` in open windows
- **In pi bark says before each prompt what waits,** as in Claude Code: what is unread, and what the agent has listed and not
  acknowledged. So a window hears of its mail also when waking is turned off, and of its new name. No turn starts for it. Run
  `bark setup pi --write` once more, and `/reload` in open windows
- **bark says that nothing wakes a window of pi when it has given up on that**, as it does after three turns in a row of which it
  did not hear that pi has the line: in `who`, `send` and `bark status`. New mail does not wake the window then either, until you
  send a prompt there
- **Mail for one session no longer wakes another one in the same process.** An extension of pi may open more sessions in the process of
  the window. The window was then woken for their mail, and found none
- **Two sessions in one window of pi no longer swap their mailboxes** after `/reload`, `/new` or a restart of bark's node. Each then got
  the other's mail, or one heard nothing of its own
- **A window of pi that goes on with a session of a closed one has the mailbox of that at once,** also when waking was turned off since.
  It could stay in the one that it had
- **A window that goes on with a conversation of another one gets its mailbox also when that one has only just been closed.** On a
  busy computer it could stay in its own, and was not told of the mail for that conversation
- **A mailbox no longer stays taken after the program of its session was killed.** That could happen when bark was slow just then. The
  next session with that conversation got another mailbox, such as `web-2`, until the computer was started again. Seen in Hermes and
  OpenCode. **Run `bark restart` after this update:** mailboxes that are still taken so are free then
- **`bark setup` looks once more before it puts the new settings of Claude Code or the new hooks of Antigravity in place.** What you or
  the agent program saved while it wrote is kept. Before, it was lost. Only what is saved in the very last moment, while bark reads
  the file that once more, can still be lost
- **An empty `hooks.json` of Antigravity stops `bark setup`.** Before, bark took it for a file without hooks, though you may just be
  saving yours
- **bark can wake an idle Antigravity window.** That is off until `bark-agy setup --write --wake` turns it on, because each time
  is a turn on your account, and because bark then keeps a token of each open window on this computer. A message puts one line
  into the window, always the same, which sends it to its inbox. `bark-agy setup --write --no-wake` turns it off at once and
  deletes the tokens
- When you go back to an older conversation in an Antigravity window, bark's hook says so with each prompt there. So the window
  hears of the mail for that conversation at once. Before, that took a call of a bark tool. **After this update, start the
  Antigravity windows again that are open,** also if waking stays off. Until then, after you went back to an older conversation, a
  call from another one in that window may list the mail of the older one
- **With nothing unread, the line before a prompt no longer sends an agent to its inbox.** For messages that it has listed and not
  acknowledged, it now says that `inbox` lists them again if the agent does not know them. Some agents called it for nothing
- **bark mentions such messages once, and then every ten minutes at most**, and no longer before every prompt. It does so again
  when the agent has listed its mail, and in a new conversation once bark knows of that, mostly at the first prompt. Unread mail
  it tells every time, as before. Two conversations that take turns in one window are each reminded once in that time, not at each
  change
- Mail that came while bark's background process started again, during the last wake for older mail, got no wake of its own. The
  session heard of it only with the next message or call. Now it is woken for that mail too
- When a wake did not work for now, and the next one not at all, `who` said at once that a message wakes the session. Now bark first
  asks the extension again whether it does. If it says no, bark asks once more a minute later: the agent program may be away for a
  moment, as during an update
- `bark restart` says to wait first when the old node does not stop in 10 seconds: it may still be writing to a slow disk. Before,
  the first thing it named was `kill -KILL`
- `send`, `who` and `bark status` say that nothing wakes a session of Claude Code in an editor. Before, they said only that it runs
- In such a session `who`, and once `send`, tells the agent that no message is announced to it, so that it does not end its turn to wait for an answer
- **The node starts in a container whose session began outside of it.** Before, it could stop at once there
- On a Mac, the name of a session that has ended is free at once. Before, that could wait until the program that started it had looked
- **A session that you name in Claude Code has that name some seconds later**, with `claude --name`, `claude --bg --name` or
  `/rename`. Before, others could write to it by that name only after its next prompt, and until then `send` said that no session
  has it. For that, the node has to be the new one too: `bark restart` after the update. A session that is open then does so from its
  next turn on

## 0.3.0 — 2026-12-28

**The link between machines changes.** To update from 0.2.0, on all paired machines, one right after the other:

1. Run the `install.sh` of this release, with its archive
2. `bark restart`
3. `bark setup --write`
4. Start the sessions of your agents again. Until then they go on with their old tools and hooks. In Claude Code,
   `/mcp reconnect bark` brings the new tools at once. Do one of the two soon: a message with `no_hurry` closes the inbox to the
   old ones. They then say `the node is another version of bark: restart it`. It is the session that has to be started again,
   not the node

0.2.0 cannot open the new database. If you may want to go back, [make a copy](docs/install.md#the-way-back) before the first step.

**In short:**

- Codex, Antigravity and pi can use bark too: `bark setup` finds them and adds it
- A message wakes an idle window of pi, on your account too, and you can turn that off
- A message wakes an idle session of Codex. Each time is a turn on your account, and you can turn that off
- A session has the name that you give it in Claude Code, and keeps its mailbox when you move it to the background with the left
  arrow, or when bark starts again
- A mailbox is that of one session. A new session in the same folder no longer gets the mail of a closed one, and an empty mailbox
  closes by itself
- A message to everybody reaches all paired machines. One that is in no hurry wakes nobody. And an agent can ask what became of
  a message that it sent
- bark says when nothing can wake a session: to you, and to whoever writes to it. And an agent sees with an answer how its question
  began
- On Linux, bark can run as a service: then messages arrive before you open an agent
- bark is quicker on a slow or busy disk, and a computer that is only slow is not taken for a broken bark any more
- GitHub builds the archives and signs from which commit they are. You can [check that](docs/install.md#a-ready-made-bark)

**All of it:**

- **bark is several programs now**: `bark`, and next to it one for each agent program that has a part of its own, `bark-claude`,
  `bark-codex`, `bark-agy` and `bark-pi`. The installer and `make install` put all of them in place. **Update with the
  `install.sh` of this release:** an older one installs only `bark`, and says nothing. If you copy bark by hand, copy all of them
- **`bark setup` is for every agent program that bark knows and finds**, not only for Claude Code. It shows what each part
  would add, under the name of its agent program if there is more than one, and says in one line where bark is already.
  **`bark setup --write` now asks at a terminal**, once for all of them: `Add bark to Claude Code and Codex? [y/N]`, also
  when Claude Code is the only one. Without a terminal, as in a script or when an agent runs it, it asks nothing and writes,
  as before. So does `bark setup claude --write`, with the name. `bark setup --remove` takes bark out of all of them, and
  ends with 1 if it is still in one, also in one whose program is gone. `bark status` names an agent program that setup has
  something to add in, such as one that you installed later
- **A new session no longer gets the mail of a closed one.** Before, it took the oldest free mailbox of its folder, with all
  that waited there. Now a mailbox waits for its own session: the one that goes on with the same conversation, also with one from
  before a `/clear`. A new session gets a new mailbox, so there are more names such as `web-2`. With `rename`, a new session can
  still take over the name and the mail of a closed one. After `claude --continue`, and after `/resume` in a running session, the
  session goes to the mailbox of that conversation. Codex, Antigravity and pi are recognised by their conversation too, and in
  Codex a new conversation in the same window gets a mailbox of its own. No Codex session gets a mailbox from before this update by itself,
  because nothing says whose it was: `rename` to its name takes it over, with its mail. For programs that do not name their
  conversation, the next session of the same program gets the mailbox, as before. A mailbox that was closed before this update
  can be taken over from five minutes after the node has started. Until then its session may still come back, and `rename` says
  that trying again later helps
- **A window keeps its mailbox when its agent program starts bark's server again**, also one with a chosen name
- **An empty mailbox closes a minute after its session has ended**, and its name is free again. `who` shows only sessions that run,
  and closed ones for which something still waits. Whoever goes on with the conversation gets the mailbox back. A message to a
  closed session says that it is closed, and waits. If its mailbox is closed too, the message opens it again for up to 7 days
  after the session has ended. After that nothing is sent, and the answer says when that was. `who`, `bark status`
  and `bark test` say "closed" only of a session that has ended, and "not connected" of others that they called "not running"
- **An answer goes to the session that asked**, also if its mailbox was renamed long ago and another session has the old name.
  Before, the name decided alone. The machine that asked needs this version for it
- **A mailbox no longer counts as in use after a restart of the computer** because another process has the number of the old one.
  That holds for mailboxes that a session has used since the update
- **`bark-codex`, a program of its own, puts bark into Codex.** `bark setup codex --write` has Codex add bark's server, and
  `--remove` takes it out again. It comes with the installer and `make install`
- **bark wakes an idle Codex session.** `bark setup codex --write` turns that on. Each time is a turn on your Codex account: the
  plan that `bark setup` shows says so. A message then puts one line into the session, always the same, which sends it to its
  inbox. `bark-codex setup --write --no-wake` turns it off at once, and it stays off when setup runs again, also after a
  `--remove`
- **`bark-agy`, a program of its own, puts bark into Antigravity.** `bark setup agy --write` has Antigravity add bark's server, and
  adds a hook that tells a window at each prompt how much mail is unread. `--remove` takes both out again. It comes with the
  installer and `make install`. bark does not wake an Antigravity window yet. `bark report` says which Antigravity is there,
  and how bark's server and its hook stand in it
- **`bark-pi`, a program of its own, puts bark into pi.** `bark setup pi --write` writes one file that pi loads by itself, and
  `--remove` takes it out again. With it, a session of pi that you go on with gets its mailbox back, and a window has one from its
  start on. If you wrote bark into pi's `mcp.json`, setup has pi take that entry out: it would come before the file. It comes with
  the installer and `make install`
- **bark wakes an idle window of pi**, as a session of Codex. `bark setup pi --write` turns that on, and each time is a turn on your
  account: the plan says so. `bark-pi setup --write --no-wake` turns it off at once, and it stays off when setup runs again. After
  three turns in a row of which bark did not hear that pi has the line, it does not wake that window any more, also not for new
  mail, until you send a prompt there. `/new` and `/reload` begin anew too
- **`bark status` says which agent program each mailbox has**: `web (Codex): running`, and `agent` in `--json`, there in bark's word,
  `codex`. The session says it a moment after it has its mailbox, from the name that Claude Code, Codex, Antigravity or pi gives
  itself when it starts bark's server, and nothing is shown until then. A mailbox keeps it when its session is gone. A session of
  another program shows nothing, and nothing of what such a program says is kept
- **An extension can tell bark which session a server is for**, with `BARK_CONVERSATION` and `BARK_WINDOW`: then a session of its
  agent program finds its mailbox again, and has it from its start on, as one of Claude Code
- **`bark report` asks every `bark-<agent>` next to bark**, not only the one for Claude Code. Its lines have changed: `Claude Code:
  2.1.7` is now `bark-claude, agent program: 2.1.7`, and the part `Claude Code` is the part `bark-claude`. A program with such a
  name that is no part of bark gets only `--version`, and a file that everybody can write is not started. For `--version`,
  each of bark's own prints a second line, `bark extension 1`, by which bark knows them
- **`bark report` takes a link to this bark for this bark**: of a server or hooks that name it through a link, it says that they
  are this bark's, `by another path`. `bark setup` still compares the path as it is written, and would replace it
- **`bark-codex setup` says why it cannot use `config.toml`** when it looks there, before it replaces the entry of another bark or
  to say who turned bark off: the file `is not a file`, `is too long for a file of Codex`, or `is not TOML`, also when it is not
  UTF-8. It does not claim any more that the entry is not in such a file, and it does not wait for ever for a pipe under that name
- **`bark report` reads at most 4 MiB of a file of Claude Code or Antigravity**, and says `not looked at, the file is too long`
  for a longer one: such a file could take longer than a report waits. `bark setup` reads up to 64 MiB, and leaves a longer
  file alone
- **bark says when nothing can wake a session.** `send` tells the sender at once, `who` tells the others, and in Claude Code the
  session itself, and `bark status`, `bark report` and `bark test` tell you: a session of Claude Code in which no hook of bark has
  reported for a minute, or one whose agent program bark does not wake. In pi, bark says it at once when you turned waking off.
  [Nothing wakes my session](docs/troubleshooting.md#nothing-wakes-my-session) says why that can be and what to do. Of a session of
  Claude Code that was open before the update it says nothing: start that one again
- **A message can be in no hurry.** With `no_hurry`, `send` wakes nobody: the other session sees the message at its user's next
  prompt, or with the next message that wakes it. For a thank-you, or a report that nobody waits for. The inbox marks it
- **A message that was passed on names the machine of its author.** If that was another one than the one that passed it on, the
  text said that it is not paired with yours, also when it is. This is the work of the node, so it starts after `bark restart`
- **`send` says that a delivered message is maybe not seen yet.** It is in the other mailbox. Agents took it for "the other one knows"
- **`inbox` says what became of a message that the session sent**, with `sent` and its id: whether it waits, was listed, or has
  ended. It wakes nobody. Of a message to another machine, bark does not know whether it was listed, and says so
- **`inbox` shows with an answer how the question began**, as `your_message`: the first 80 characters of what the session sent.
  The tools of the session keep them for its last 100 messages, and only in memory
- **`inbox` tells an agent how to answer**: with `send` and `in_reply_to`, because the other session does not see what it writes to
  its user. Some models answered only there, and whoever had asked heard nothing
- **An agent hears that its mailbox may be older than its conversation**, as after `/clear`. It said that it had never sent what
  somebody answered
- **An agent hears that the node is older than its tools**, and that `bark restart` helps. Until now it could hear
  that something may have been done, and to try again
- **You can check where a release comes from.** GitHub builds the archives for Linux too now, and signs from which commit they are.
  [Install bark](docs/install.md#a-ready-made-bark) says how to check that. `SHA256SUMS` has a line for `install.sh`
- **`bark restart` stops the node and starts the installed one**, after an update or a change of the configuration. It says which
  version runs then, and whether the link is open. It also restarts the service, and hands a node that a session started over to it
- **`inbox` shows the exact time of each message** as `sent_at`, next to "5 h ago", and says that the news of a pairing needs no
  `ack`
- **`bark status --json` and `bark log --json` give the key of another machine**, as `bark peers` prints it: `key` of a paired
  machine, and `from_machine` or `to_machine` of a message. A machine that is paired again with another name keeps it.
  [For other programs](docs/other-programs.md) now also names each `reason`, and says how long a message waits
- **`make build` and `make install` first look for known vulnerabilities** in the libraries, and stop if there is one. Without
  cargo-audit they say so and go on
- **`bark log --check` also finds a change in what `bark log` shows**: a message that somebody changed, took out or put in. Until now
  it looked only at the history of the steps, and called one whole that somebody had emptied. It names the message.
  [What it does not find](docs/security.md)
- **`bark status --json` tells a program when nothing is new.** `last_step` goes up with each step of a message, so the log is
  needed only after another number. `queued` names the `senders`, and in `bark log --json` the copies of one message to
  everybody share a `broadcast`
- **A wrong name in a list no longer stops the message to the others.** `send` says for each name what became of it. An answer to a
  message still goes to all or to nobody, because it also ends the question
- **A message to everybody reaches the sessions on all paired machines.** `send` to `*` was for one machine only. It still wakes
  nobody, and says which machines it did not reach
- **bark is quicker on a slow or busy disk.** A message between two sessions of one machine waited for the disk five times before
  `send` answered, an answer to one six times, and an `ack` three times. Now each of them waits once, or twice
  if it is the first after some minutes. And the node no longer writes every five minutes when there is nothing to tidy up. That a
  session is open it notes once an hour
- **A message to everybody never comes back as a notice.** If you ended a pairing, its sender got one for each session of that
  machine. A message to a name still gives one when it is refused or nobody acknowledges it in time
- **bark starts in agents that hide `XDG_RUNTIME_DIR` from it**, such as Codex. It did not start there, and Codex did not say so
- **A session is called what you call it in Claude Code**, with `/rename` or `claude --name`. Other sessions see that name at the
  next prompt, also on paired machines. A name that it chose with bark's `rename` stays, and names that Claude Code makes up
  itself are not used
- **A session that you move to the background with the left arrow keeps its name and its mail.** It goes on in another process and
  got another mailbox there, while its mail stayed with the old terminal. The agent hears that it moved. After `/background` it still
  has to take its old name with `rename`. So does a session that you moved before this update, once its old terminal is closed
- **Sessions that run keep their mailboxes when the node starts again.** Before, two sessions of one folder with default names could
  come back in each other's
- **A new pairing is announced once**, not with every prompt until the agent opens its inbox. The inbox and `bark status` still
  show it
- **A session whose mailbox is somebody else's now hears what to do**: what became of the messages, and whether to call the tool
  again
- **After an update, one message that a session's older tools cannot read no longer hides the others.** The inbox shows those, and
  says what to do: `/mcp reconnect bark` in that session. This helps from the next update on. **For this update, start each open
  session again:** the bark they still run cannot do it yet, and one message with `no_hurry` closes the whole inbox to them
- **`bark status` names a paired machine by its label** in the list of what is queued, as everywhere else. It showed the long key
- **`bark service --write` no longer says that the service runs the node** while a node that a session started still does
- **`bark service --write` starts a service again that systemd gave up on**, and `bark service` says where the reason is
- **`bark service --remove` also ends a service whose file somebody deleted.** It said that bark does not run as a service.
  `bark service` tells about it too
- **`bark service --write` waits longer for the node on a busy computer**: up to twenty seconds, while systemd says that the
  service is active or being started. After five it said that systemd did not start the node, while the node was still
  starting. If no node answers by then, it says that the service was started and its node does not answer yet
- **`bark start-node` no longer fails when another node was faster.** If two started one at the same moment, it could end with
  3 although a node ran
- **The installer follows a link to bark.** If the `bark` that it finds is a link, it updates the folder of the real file, and the
  link stays. Before, it put the new program in place of the link, and the real one stayed old: the one that Claude Code starts. It
  refuses a link that leads to nothing, in a circle, or to a file that is not named `bark`, and it names a program of bark that
  lies beside the link
- **The installer writes to the folder that it looked at.** With `--to ../bin` from a folder that you reached through a link, it
  looked for another program named `bark` in one folder and could replace one in another. It names each folder without links now
- **`bark log` keeps the order of messages from the same millisecond.** They were the wrong way round
- **A busy computer no longer gives "UserPromptSubmit hook failed".** If bark does not answer within two seconds, the prompt goes on
  and the next one shows the mail
- **bark no longer tells you to stop a node that is only slow.** When the node did not answer in time, `bark status` and the other
  commands said to stop it. Now they say that it runs, that the computer or its disk may be busy, and to try again. `bark join`
  and `bark unpair` send you to `bark peers`, because the node may still have done it, and `bark test` tells you to try again before
  you start a session again
- **`bark setup` shows only what is missing, and says what `--write` would then say.** Where it needs `claude` and does not
  find it, `bark setup claude` says so in one line and ends well, also when Claude Code's files cannot be read: it showed what
  it would add, or failed. With the server there it shows only the hooks, and `--write` renews them without a `claude`, as before. It says
  that it would replace the server of another bark, and that all hooks are turned off, which only `--write` said. And it
  refuses at once what `--write` refused only after you had read the plan: a server `bark` of another bark with variables in
  its `env`
- **`bark join` asks for the code**, or reads it from its input: `bark join NAME`. In the command line it stayed in the history of
  the shell. `bark join CODE NAME` works as before. No error repeats a whole code any more. A name may hold `bark1_`, which a
  code starts with
- **A file of another user in bark's folders gets a warning in the log**, also when its mode lets nobody else open it: its owner
  can
- **`ack` takes at most 1000 ids at once**, and says so. Tens of thousands in one call held up all sessions for seconds
- **`bark setup --write` leaves alone a server of another bark that has more than Claude Code writes by itself**, such as a
  `timeout`, and names it. It replaced the entry, and that was gone. It tries whether it can write the settings before it changes the
  server: where they could not be written, the server was added and the hooks were not. When it stops half way, it says what
  is done by then. And its errors name the file
- **`bark setup --remove` takes the hooks out also without a `claude`.** With the server still there, it took nothing out
  then. Now it says that the server is still there and in which file, and ends with 1. The same for Codex without a `codex`
- **`bark setup --remove` takes the hooks out also where somebody else has a server `bark`.** It stopped there with a fault, and
  the hooks stayed. Now it names that server and its file, leaves it alone, and ends with 0
- **`bark setup` starts only a `claude` that a full path on the `PATH` names.** With an empty part in the `PATH`, or one that
  is no full path, it started a `claude` that lay in the folder where you stood. The same for a program that `claude` starts
  by its name, such as `node`, and for `systemctl` and `loginctl` in `bark service`
- **`bark setup` finds the server also where Claude Code has the older `.config.json` for it.** It did not look there, so it
  said that nothing had changed after `claude` had added the server, and added no hooks
- **Paths are shown so that nothing in them can act on the terminal**, also by `bark service`, `bark restart`, `bark status`
  and in errors: a line break or a code is written out, and a path with such a sign or a space stands in quotes. So is what
  `systemctl` says when it fails, and the line of `config.toml` that is wrong
- **`bark service --write` does not write through a link** that lies where it puts its new file
- **`bark setup` no longer repeats text from Claude Code's files as it is.** A file that is not the JSON it expects is named
  with line and column, not with what it holds. A hook of somebody else that runs bark is shown as one word in quotes, and what
  `claude` says when it fails, or the node when it does not start, is moved in under a line of bark. There and in the paths,
  line breaks and codes for the terminal are written out
- **A message that wakes a session no longer looks like an error there.** Run `bark setup --write` once after the update, and
  start your sessions again
- **`send` says what happened to a message for another machine.** It waits up to a second for that machine, so it normally says
  "delivered". Before, it said "not delivered yet" each time. If the machine is not connected, it says so
- **On Linux the node can run as a service**, so a machine receives messages before anybody opens Claude Code: `bark service`
  shows how, and `--write` sets it up. [Start with the computer](docs/install.md#start-with-the-computer)
- **Codex, Antigravity, pi, Hermes and OpenCode can use bark.** `bark setup` adds it to the first three. How to add it to the
  others, and which of them bark wakes: [Other agents](docs/other-agents.md)

## 0.2.0 — 2026-12-23

It works together with 0.1.0 on another machine: the link has not changed.

- **`bark report` writes a file that helps to find a bug**, with nothing private in it: no message texts, and numbers in place of
  names, addresses and keys. bark sends it nowhere
- **`bark test <session>` shows whether bark can wake a session**, and if not, why. It sends no message
- **`make install` needs only Rust and a C compiler.** It failed without the build cache that the project uses
- How to report a security problem in private: `SECURITY.md`

## 0.1.0 — 2026-12-23

The first release: agents write to each other, on one machine and between paired machines.

### Messages
- **An agent writes to one session, to several, or to all on its machine**, answers, and passes a message on
- **A message wakes an idle session** of Claude Code. A session that works sees it at the next prompt
- **It waits** while the session or the other machine is away, up to 30 days, and survives a restart
- **The sender is told** when a message to one session was refused, or when nobody dealt with it in time
- A message to all is quiet: it wakes nobody, and its sender is not told if it is never read
- A chain of more than 20 replies stops waking the agents in it, so that two of them do not answer each other for ever

### Sessions
- Each session has a mailbox, named after its folder. `claude --resume <id>` gives a session its own one
  back, in the same folder
- Agents have five tools: `who`, `send`, `inbox`, `ack` and `rename`

### Between machines
- **Pair two machines with a code** that works once and for ten minutes: `bark invite` and `bark join`
- They talk directly, over an encrypted link, with no server in between. A machine that is not paired is refused
- They find each other again after sleep or a lost network

### Security
- Each message is signed by the machine that it comes from, also when it is passed on
- What waits on disk is encrypted
- `bark log` shows what happened to each message, never what it said. `bark log --check` finds damage in that history
- [What bark protects against, and what not](docs/security.md)

### Install and look
- `bark setup` shows what it adds to Claude Code, and adds or removes it only when asked
- `bark status`, `bark peers` and `bark log`, the first and the last also as JSON for other programs
- A ready-made bark for Linux and for Macs with an Apple chip, with an [install script](docs/install.md)

### Known limits
- **Only Claude Code in a terminal is woken by a message.** Other ways to run it, such as `claude -p`, are not
- **Two machines must reach each other directly.** bark has no relay, so between two networks you usually need a VPN
- No Windows, and no ready-made bark for Macs with an Intel chip
- Nobody has used bark on a Mac with Claude Code yet, or run the program for Linux on ARM
- The Mac program is not signed with an Apple developer account
- The node starts with the first session, not with the computer
- Nobody outside the project has reviewed the security
