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
