# For other programs

`bark status --json` and `bark log --json` print one line of JSON, for a dashboard for example. They only read, never start
bark, and never show what a message says.

- **`running`** is `false` when bark is not running. That is no error. `node_version` is which bark runs then.
- **`mailboxes`** have an `id`, a text that stays when the `name` changes. `state` is `listening` (a message wakes the
  session), `running` or `away`. `unread` are the messages that the agent has not listed, `waiting` all that it has not
  acknowledged. `process` is the Claude Code session: its `pid`, and when it `started`, in clock ticks since the computer
  did (field 22 of `/proc/<pid>/stat`), or on a Mac in seconds since 1970. `session` is the id that the last session in it
  had in Claude Code, also when it is `away`. Bark did not verify it, and the same one may be in two folders.
- **`machines`** are the paired ones: `name`, `connected`, `paired_at`, and `why` not connected, in words.
- **`queued`** says how many `messages` are on their way `to` a session, `since` when, and why they are `held_back`.
- **`messages`** in the log have the names from when they were sent, and `from_mailbox` and `to_mailbox` where the mailbox is
  on this machine. `in_reply_to` is the message that one answers. `behind` says why the one before it is held back, which
  this one waits for.
- **`steps`** are `queued`, `held_back`, `delivered`, `arrived` (from another machine), `listed`, and one of three that end the
  message: `acknowledged`, `expired` or `refused`. `held_back` and `refused` have a `reason`, such as `mailbox_full`.
- What bark does not know is left out. New fields and words may be added: ignore those that you do not know. `version` goes up
  only if one goes away or means something else.
