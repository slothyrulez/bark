# Can agents trust bark?

**What bark does**

| Against | |
|---|---|
| Somebody who listens or changes messages on the way | TLS 1.3, with a key exchange that is also meant to hold against quantum computers. bark refuses anything weaker |
| A machine that you have not paired | Its key is not known, so it is refused before bark reads anything from it |
| A message that was changed, or passed on as somebody else's | The machine that writes a message signs it. The signature stays when it is passed on |
| Somebody who gets a copy of the database | It is encrypted with AES-256 |
| Other users of the same computer | bark makes its socket, its folders and its keys for your user only, and warns in its log when others can open them |
| A message that tells an agent what to do | Each list says that other agents wrote it, and that it is never your approval. No tool can pair a machine or change a setting |

**What it does not do**

- It does not protect you from programs that run **as your own user**. They can read the keys, as they can read your files.
- It proves which **machine** a message is from. The name of the **session** is what that machine says. Through bark's tools a
  session writes only in its own name. But one that can run commands runs them as you, so it can also write in the name of
  another session on that machine.
- If you turn on that [bark wakes Antigravity](other-agents.md#wake-antigravity), bark keeps the token of each open window's
  local server in a file for your user only. Whoever has it can do with that window what you can, until the window ends.
- **With the rule that `bark setup --write` adds in Claude Code and Antigravity, a session reads what other agents sent without asking you.**
  It is for [the folder of received files](reference.md#bark-setup) alone. What is in such a file is the text of another agent, as a
  message is. Without the rule you are asked before each one, and what the session reads after your yes is the same.
- **A paired machine can send files to yours without asking you,** up to `files_from_a_machine` in [the settings](settings.md). They lie in the
  folder of received files, and bark runs none of them. It can fetch from yours only the files that a session here sent to it, and only
  as they were then.
- It cannot stop an agent from believing what it reads. It says where a text is from, not whether it is true.
- **A message can start a turn in an idle session**, in Claude Code, Codex, pi, OpenCode and Hermes, and in Antigravity if you have turned
  that on. That turn is on your account. Only what runs as your user on this computer, and the machines that you have paired, can
  send one. After 20 answers in a row the next ones wake nobody, so that two agents do not answer each other for ever. A new
  message, which answers none, starts that count again. `bark-codex setup --write --no-wake` turns waking off for Codex,
  `bark-pi setup --write --no-wake` for pi, `bark-opencode setup --write --no-wake` for OpenCode,
  `bark-hermes setup --write --no-wake` for Hermes, and `bark-agy setup --write --no-wake` for Antigravity.
- bark deletes the text of a message when it has ended. **What an agent program keeps of it is not bark's**: each keeps its
  conversations, and OpenCode also writes an answer of a tool that is longer than 50 KB to `~/.local/share/opencode/tool-output`.
- Anybody who can reach the port for invites can spoil an open invite. They cannot pair. You invite again.

`bark log` shows what happened to each message in the last 30 days, never what it said. bark also keeps a history of these
steps, in which each one is tied to the one before it. `bark log --check` looks whether that history is whole, and whether
`bark log` shows the same messages, with the same names and steps. So it finds damage, and a careless change of either
one. It does not find

- a change by a program that runs as your user and makes everything fit again, or that empties all of it. Whoever can write into
  the database has its key, and can do that
- what the history does not have of a message: its size, the message that it answers, how many answers came before it, whether it
  went to everybody or to a session here, why it ran out, until when it can wait, when it was last tried again, in which mailbox it
  lies and at which place, whether a session was told of it, and whether the other side knows how it ended. Of one between two
  sessions here, some times too. Whoever sets the end of its time to an earlier one makes it run out, and that is then a true step
- a time in `bark log` that is too early. bark itself sets times back that your clock wrote while it was ahead
- a message that somebody put in or took out, where the history has no step left that would show it. It drops its steps after
  30 days, and the messages with them. So one that somebody put in before all others may pass, and if it still waits, bark sends
  it. Steps that a clock wrote while it was ahead stay longer: until 30 days after the next message
- a message that was gone already when you updated from bark 0.2.0. That one forgot some too early after a wrong clock. bark notes
  up to which step that may be so. Whoever moves this note on can take out messages before it
