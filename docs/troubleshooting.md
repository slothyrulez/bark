# When something is wrong

- `bark status` says which version runs, and shows the mailboxes, what is queued and why, and where the node writes its log.
- `bark peers` shows whether the other machines are connected, and if not, why.
- An agent hears nothing? It must have started after `bark setup --write`.
- `bark test web` wakes the idle session `web` on this machine, without a message. That session then says in its own terminal that
  the test arrived. If it cannot be woken, bark says why.

## Report a bug

`bark report` writes a file into the folder that you are in. It works without a node too. bark sends it nowhere: read it, and send
it yourself.

- **In it:** the versions of bark, `bark-claude`, Claude Code and the system, whether bark is in Claude Code as it should be, the settings, how the
  node stands, what became of the newest 50 messages and when, how long they are, and the end of the log.
- **Never in it:** the text of a message, a key, an address, or the name of a session, a machine or a folder. They have numbers,
  such as `session-1`. In the log and in errors only words stay that bark knows, and `***` stands for each other one.
- **What it still tells:** how many sessions and machines you have, when they wrote to each other, and how long each message is.
