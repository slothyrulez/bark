# For other programs

`bark status --json` and `bark log --json` print one line of JSON, for a dashboard for example. They only read, never start
bark, and never show what a message says.

- **`running`** is `false` when bark is not running. That is no error. `node_version` is which bark runs then.
- **`mailboxes`** have an `id`, a text that stays when the `name` changes. `state` is `listening` (a message wakes the
  session), `running` or `away`. That is also a mailbox that `bark status` calls closed, because its session has ended.
  `nothing_wakes` is `true` for one that is `running` and that nothing wakes, and is left out
  where bark is not certain of that ([why](troubleshooting.md#nothing-wakes-my-session)). `unread` are the messages that the
  agent has not listed, `waiting` all that it has not acknowledged. `process` is the session: its `pid`, and when it `started`, in clock ticks since the computer
  did (field 22 of `/proc/<pid>/stat`), or on a Mac in seconds since 1970. For Codex, where one process
  serves all sessions, it is the `bark mcp` of the session. `session` is the id of the conversation that the last session in it
  had, also when it is `away`: from Claude Code, Codex, Antigravity and pi. Bark did not verify it, and the same one may be in two
  folders. `agent` is
  the agent program of the last session in it, also when it is `away`: today `claude`, `codex`, `agy` or `pi`, the word in the name
  of the program `bark-<agent>` that knows it. A later bark may know more, so take any word of small letters, digits and `-`.
  It is left out for a session of another program, or of an older bark, and as long as the session has not said it: a
  session has its mailbox first, and says a moment later which program it is.
- **`machines`** are the paired ones: `name`, `key`, `connected`, `paired_at`, and `why` not connected, in words. The `key` is
  the one that `bark peers` prints. It stays the same when you pair the machine again with another name.
- **`queued`** says how many `messages` are on their way `to` a session, `since` when, and why they are `held_back`. For a
  session on another machine, `to_machine` is the `key` of that machine. `senders` says whose they are: the `mailbox`, which
  is the `id` in `mailboxes`, its `name` now, and how many `messages`. The one with the oldest message is first. A sender
  whose mailbox is gone has no `mailbox`.
- **`last_step`** is the number of the newest step of any message. It only goes up. A pairing that is made or ended
  and a new name of a mailbox move it too. While it is the same, no message took a step, so ask for the status as often as you
  like and for the log only after another number. Read the number first and the log after it, never the other way round. What
  the number does not tell:
  - A session that comes, goes or gets busy, a new mailbox, and a machine that connects or drops are no steps. The status
    shows them.
  - The log and the counts show a message as `expired` from the moment its time is over. The number moves only when bark
    notes that, up to 5 minutes later. So read the log now and then all the same, if a late `expired` matters to you.
  - Only the first time that a message is held back for a reason is a step. Later tries only move the time of `held_back`.
  - With another database the number starts again, and it can come to the same number with another log. So look for another
    number, not for a higher one, and read the log anew after bark was not `running`.
- **`messages`** in the log have the names from when they were sent, and `from_mailbox` and `to_mailbox` where the mailbox is
  on this machine. Where it is on another machine, `from_machine` or `to_machine` is the `key` of that machine. The name after
  the `@` is the one that the machine has now, or its key once it is not paired any more. `in_reply_to` is the message that
  one answers. `broadcast` is in each copy of a message to everybody, and the same in all copies of one, on the machine that
  sent it. A copy that came from another machine does not have it. `behind` says why the one before it is held back, which
  this one waits for.
- **`steps`** are `queued`, `held_back`, `delivered`, `arrived` (from another machine), `listed`, and one of three that end the
  message: `acknowledged`, `expired` or `refused`. `held_back` and `refused` have a `reason`, if bark
  knows it.
- **A `reason`**, also in `behind` and in the `held_back` of `queued`, is `mailbox_full`, `unknown_recipient`, `too_large`,
  `too_deep`, `bad_signature`, `not_theirs`, `one_at_a_time`, `no_room`, `files_too_large`, `files_changed`, `bad_files` or
  `unpaired`. Only `mailbox_full`, `one_at_a_time` and `no_room` hold a message back, and bark tries again. Each of the others
  ends it. [What became of it](reference.md#what-became-of-it) says each in words.
- **A message to another machine never gets `listed` here.** That machine tells only that it has the message, which is
  `delivered`, and how it ended. `listed` is in the log of that machine.
- **How long:** a message waits for its session for 30 days, or as long as `message_ttl` says, and one to everybody for 24
  hours at most. Then it is `expired`. The mailbox of a session that is `away` stays for 30 days after its last session; what
  still waits in it expires then. One in which nothing is left is gone from `mailboxes` a minute after the session has ended. It
  has the same `id` when it is there again. A message stays in the log for at least 30 days after it ended.
- What bark does not know is left out. New fields and words may be added: ignore those that you do not know. `version` goes up
  only if one goes away or means something else.
