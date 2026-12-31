# Extensions

bark passes messages. What it has to know about one agent program, such as Claude Code or Codex, is in a program of its own: an
extension. `bark-claude`, `bark-codex`, `bark-agy`, `bark-pi`, `bark-opencode` and `bark-hermes` come with bark. This page says what bark expects of one, for whoever
writes another.

## Where it lies and what it is called

- **Next to `bark`, in the same folder.** When `bark` is started through a link, also next to the real file. bark never looks
  for an extension on the `PATH`.
- **`bark-<agent>`**, where `<agent>` is small letters and digits, in parts with `-` between them: `bark-claude`,
  `bark-open-code`. The installer takes a program with such a name from the archive and no other.
- **A file that can be run, and that not everybody can write.** `bark report` does not start one that is open to all.

## What it answers

bark starts an extension with `--bark` and the full path of the bark that asks before the command:
`bark-<agent> --bark /home/you/.local/bin/bark state`. Only `--version` comes without it. Where bark asks and the extension
answers, which is `--version`, `state` and every `setup`, the extension gets nothing to read from. A hook takes bark's place,
and has what bark had.

That path is the one by which bark knows itself: on Linux the real file, on a Mac the link that it was started through. bark
starts the extension in the folder that its user is in, which may be a project with settings of its own for the agent program.

| Command | What it prints | Exit code |
|---|---|---|
| `--version` | Two lines: `bark-<agent>` and its version, then `bark extension 1` | 0 |
| `state` | First `agent: ` and the version of the agent program. Then sentences of its own about how bark is set up there | 0, also when the agent program is not installed |
| `setup` | What bark needs in the agent program, or that nothing is missing. It changes nothing | 0, 3 or 4, or 1 with the reason on stderr: see below |
| `setup --write` | What it changed, or that nothing had to | 0, or 1 with the reason on stderr, or 4 in one case: see below |
| `setup --remove` | What it took out, or that there was nothing | 0 or 4, or 1 with the reason on stderr: see below |
| `wake --ask` | Nothing that bark reads | 0 if it wakes sessions, 3 if it would but its user turned that off, or if what wakes the others does not run in this session, 5 if not yet, anything else if it does not |
| `wake` | Nothing that bark reads | 0 if the session was told that it has mail, 3 if its user turned that off, 5 if it cannot for now, anything else if it could not |

An extension may have more commands. `bark setup <agent>` starts `bark-<agent> --bark … setup`, with `--write` or `--remove` if
it has one, after it has asked that file for `--version`. `bark hook` starts `bark-claude`, without asking first, and there the
extension takes bark's place as the same process, so what Claude Code writes to a hook and the hook's exit code pass as they
are. Every `setup` runs as a child of bark, which has something to do afterwards: it keeps what setup found, for `bark status`.

`bark setup` without a name asks every extension that bark has a name of an agent program for, after `--version`: first
`setup` alone, with ten seconds and 16 KiB for what it prints, and what it prints is kept and shown together with the
others. A plan that is longer, or later, leaves that extension out. Then, after one yes for all, `setup --write` of each that
showed a plan, with its outputs as they are. At a terminal the yes may come late, so bark asks `setup` alone again right before
each `--write`, and starts it only if the plan is still the same. After a `setup --write` that ended with a fault, bark asks
`setup` alone once more, to know how things stand. `bark setup --remove` asks nothing first: it goes to every extension of this
bark, without a limit of time, and shows what each says when it is done, except after a 4.

## `--version` comes first

The folder next to bark is often one that other programs are in too, and one of them may be called `bark-something`. So the
first thing bark asks a file is `--version`, with no other argument: the one question that every program knows, and no path of
yours in it. Only when the answer is these two lines and nothing else, and the program ends with 0, does bark ask it anything
else:

```
$ bark-codex --version
bark-codex 0.3.0 (1a2b3c4)
bark extension 1
```

- **The first line is `bark-<agent> <version>` or `bark-<agent> <version> (<commit>)`.** Its name and a number is what most
  programs print, so this line alone does not make an extension.
- **`<version>`** is two or three numbers of at most five digits, with dots between them. Before a release it may go on with
  `-`, a word in small letters and perhaps a number, as in `0.3.0-rc.1`: at most 20 characters after the `-`.
- **`<commit>`** is 7 to 40 digits and letters from a to f, with `-dirty` after them if it was built from changed files.
- **The report shows the word before a release only if bark knows it**, as it does `rc`, `alpha` and `beta`. For any other
  word it shows `***`: `0.3.0-***`.
- **The second line is `bark extension 1`.** The number is that of this page. It goes up when bark expects of an extension what
  one written for the old number does not do. An extension with another number is asked nothing more, and the report says
  which one it is and `made for another bark`. In bark's repository, `bark_client::EXTENSION` is both lines after the name.

## `setup` alone

How `setup` ends, without `--write` or `--remove`, says which of four it is, so that bark does not have to read the sentences:

| Exit code | What it means | What it prints |
|---|---|---|
| 0 | `--write` would change something | The plan, on stdout: what is missing, and nothing that is there but what a yes would cost |
| 3 | Nothing to do: all is there already | One sentence on stdout, such as `bark is already in Codex.` |
| 4 | The extension does not find its agent program, and needs it for what is to be done | One sentence on stdout. It is no fault |
| 1 | It cannot say, or `--write` would refuse | The reason on stderr, nothing on stdout |

- **What is shown is what `--write` does.** Whatever `--write` would refuse before it changes anything, `setup` alone refuses
  too, with 1: an entry that somebody else made, a file that it cannot read. Nobody shall say yes to a plan that then fails.
  `setup` alone refuses what it can see without writing, such as a folder that the system says its user may not write into.
  That a file cannot be written for another reason shows only when `--write` tries: so `--write` tries whether it can write
  each file before it changes the first thing, and ends with 1 while nothing has changed. It keeps nothing from that try: the
  agent program, or another setup, may write there meanwhile. And when it stops half way after all, it reads how things stand
  and says what is done with what failed.
- **An entry is this bark's when it has the path that `setup` was given, letter for letter.** Another path to the same file
  is the entry of another bark, and treated as one. Only `state` looks whether two paths lead to one file.
- **An entry is bark's at all only when its program is named `bark`** and gets what bark's own entry gives it. Any other one
  with the name `bark` is somebody else's server, and `setup` leaves it alone.
- **3 also when somebody turned bark off there** and setup would not turn it on. The sentence says so.
- **3 is about the files of the agent program.** `--write` may then still do something that fails, and end with 1: the one
  for Claude Code starts the node.
- **4 only where the agent program is needed.** `bark-codex` always needs `codex`, which keeps the server, so, started by
  bark, it says 4 first of all, whatever else is wrong. Started by hand without `--bark`, it first looks for the bark beside
  it. `bark-claude` needs `claude` only when the server has to change: where the server is there, it shows a plan for the
  hooks or says 3, with or without a `claude`. Where 4 is said, it is said whatever the files hold, but for a rule that has to go:
  that is a plan, and ends with 0.
- **Without an agent program that it needs, `--write` ends with 1,** before it changes anything. The one exception is a rule that
  has to go, see [`reads`](#reads): the extension takes that out itself, says that nothing else changed, and ends with 4.
  Not with 0, as bark takes that for "bark is in" and keeps it. `bark setup` ends with 0 then, as nothing is wrong.
- **4 says what was looked for**, such as that `codex` is not on the PATH, and not that the agent program is not installed:
  somebody may start theirs in another way.
- **Look for the agent program once, and start the file that was found.** `bark_client::on_path` gives it: the first file
  with that name that this user may run, in a part of the `PATH` that is a full path. An empty part, or one that is no full path,
  leads to the folder where somebody stands, and a file with that name in the repository of somebody else is not their agent
  program. Started by a bare name, the system would look again and take that one.
- **Say in the plan what `--write` will complain about after it has written**, such as that Claude Code has all hooks turned
  off. And what it would replace.
- **Not 2.** A program gives that for a command line that it does not know.
- **Say in the plan what a yes costs the user**, such as that bark will wake sessions on their account, and how to have bark
  without that. `bark-codex` does.
- **Not how to have it done.** The plan ends with its last fact. bark adds the line with the command, `bark setup --write` or
  `bark setup codex --write`: it knows by which command somebody came, and says it once for all agent programs.
- **The reason on stderr starts with `bark: `**, as bark starts a fault. When bark asks all extensions it leads the reason in
  with `bark leaves Codex out: ` in place of that.
- **`bark setup` itself ends with 0** for 0, 3 and 4. The numbers are for bark. An extension that something ended before it
  was done gives 1, and bark says which program that was.

In bark's repository they are `bark_client::NOTHING_TO_DO` and `bark_client::NOT_INSTALLED`.

## `setup --remove`

Somebody who deletes bark runs this first, perhaps from a shell that does not find the agent program, or after they deleted that.
So an extension without its agent program still looks into the files that it can read:

| Exit code | What it means | What it prints |
|---|---|---|
| 0 | bark is out, or was not there | One sentence on stdout |
| 4 | Nothing of bark is there, and the agent program is not found | One sentence on stdout. It is no fault, and `bark setup --remove` does not show it |
| 1 | Something of bark is still there, or it cannot say | The reason on stderr, with what is left and in which file |

- **It takes out what is bark's, and names the rest with its file**: a server or a hook of somebody else that has bark's name or
  runs bark stays, and does not keep bark's own from going out. That is the same with and without the agent program, and also
  when bark's own cannot go. Where the agent program does not tell from which file it has something, as Codex, it says that it is
  from another file than the usual one.
- **It has the agent program take out only what it has seen to be bark's.** `codex mcp remove bark` takes out whatever has that
  name, so `bark-codex` first looks whose it is in the file that this changes.
- **It takes out what it can without the agent program**, such as hooks, before it says that the rest is still there.
- **0 and not 4 if something of somebody else stays that runs bark or has its name**, such as a hook with a longer command, or
  a permission that the user gave to a command of bark. The sentence names it: after a 4 nobody would read it.

## `state`

`bark report` asks for it, and puts it in a file that people send to others. So:

- **The first line is `agent: ` and a version**, such as `2.1.7`, in the form that `<version>` has above. If there is none,
  exactly one of `not found`, `does not start`, `does not answer`, `says nothing`. Then no more lines are needed. They are
  allowed: what an extension reads from files it can say also when the agent program hangs.
- **Take the version from the line that the agent program has for it, as a whole**, such as `codex-cli 0.180.0`, and not the
  first number in what it prints: that may be an address. A program that prints its number and nothing else, as `agy` does
  with `1.6.4`, has no such line: then take the first line that is a version as a whole. bark looks at it again, and shows
  anything else as `not a version`.
- **The other lines are fixed sentences of the extension**, such as `Server: starts this bark`. No value from a settings file,
  no text that the agent program printed, no path, no address, no token. bark replaces every word that it does not know by
  `***`, and takes out what a terminal would not show as it is. But the extension is the one that knows what is private there.
- **A path that names bark is this bark's by its text, or because it leads there through a link.** Then the entry starts this
  bark, and the report says so, and that it does by another path, since `setup` would replace it: `Server: starts this bark,
  by another path`. `same_program` tells, and `Asks` has these sentences. A second name of the file, a hard link, is another bark: the extensions do not lie
  beside it. `setup` goes by the text alone, because it writes the path that it was given.
- **At most 20 lines of 200 characters.** bark cuts the rest. It reads 16 KiB at most, and the report says
  `cut after 16 KiB` when there was more. A last line that ends there
  without its line end is not shown: its start could read as something else.
- **Within 9 seconds.** The extension asks its agent program with limits of its own, and ends it when they are over. bark
  waits 10 seconds for `state` and 5 for `--version`. Then it ends the extension, and with it what the extension started,
  as far as that has not left the extension's group of processes.
- **Read at most 4 MiB of a file.** How long a file takes goes by what it holds, and a longer one was seen to take more
  than those seconds. Say a fixed sentence for it, such as `Hooks: not looked at, the file is too long`. `setup` may
  read more: nobody waits there with a limit. Under the name of a settings file there may also be a pipe, which never
  ends, or a link to something without end: read only what is a file. `read_file` does all of that.
- **Asking changes nothing.** Ask the agent program in the way that leaves all as it is: Antigravity, for one, updates itself
  when it is started, unless a variable tells it not to. And ask it from a folder that is no project, such as `/`, so that no
  project's settings answer.
- **bark must know the words.** It has a list of the words of its own texts. An extension that comes with bark adds the words
  of its sentences there, and every part of the name of its agent, as `open` and `code` for `bark-open-code`, and a test
  shows that none of them is hidden.

An example, from `bark-codex`:

```
$ bark-codex state
agent: 0.180.0
Server: missing
Waking: off
```

## `reads`

Some agent programs ask their user before a session reads a file outside of its project. A session that mail woke then stops at that
question when it gets a file, with nobody there. For Claude Code and Antigravity `setup` adds a rule for the folder of received files,
and `bark status` asks the extension, with `reads`, how that stands. It answers with one line within 2 seconds:

| Line | What it says |
|---|---|
| `free` | The rule is there, and no other one that the extension sees goes before it |
| `no rule` | It is missing, and `setup --write` adds it |
| `asks` | A rule of the user goes before it or may do so, or `setup` cannot add it. `setup` says why |
| `has to go` | A rule of bark's is there for a folder that gets none now, such as a link, so sessions may read more than received files. This one is said also where the rest of bark is not in |
| an empty one | bark is not in this agent program, or the extension cannot tell |

bark asks only the extensions of these two. In Rust, `received` of `bark-client` has the rule, how it goes into the settings and comes
out, and these words. An agent program gives it only a `Form`: how it writes such a rule, and which paths it cannot name.

## Which session a server is for

`bark mcp` gives one session its tools and its mailbox. A session that goes on later is to find its mailbox again, so bark has to
know which one it is. Claude Code says that by itself. For another agent program its extension can have two variables set, only for
the server and not for the agent program itself:

| Variable | What it says |
|---|---|
| `BARK_CONVERSATION` | The id of the session, at most 100 bytes, the same when somebody goes on with that session. Empty, if you cannot tell |
| `BARK_WINDOW` | `true`, if somebody sits in a window of this session. Then it has its mailbox at once. With anything else, or without it, it gets one with the first call of a tool, so that a script does not take the mailbox of a session that is closed for now |

- **With `BARK_CONVERSATION`, also an empty one, nothing counts that Claude Code says.** An agent program that somebody starts in
  a terminal of Claude Code has the variables of that session, and hands them on to its servers. `BARK_WINDOW` alone does nothing.
- **An id holds for as long as the server runs.** What waits for mail, or asks at a prompt, names its session too, and never moves a
  server that was started with another id. If the agent program goes on with another session, start another server for that. With an empty
  one, bark goes by what waits for mail.
- **It is a hint and proves nothing.** Every program can set it. A session gets only a mailbox that no other one uses. The one exception is
  [the next `bark-<agent> session` of the same session](#an-agent-program-with-many-sessions-in-one-process).
- **Look at the id before you hand it on.** Some agent programs read it from a file that somebody else may have written, or run
  what a variable of a server starts with.

## `wake`

A session of Claude Code is woken by a hook, which waits at the node while the session is idle. An agent program without such
a hook does not hear from bark that mail has come. Its extension can tell it, if the agent program has a way to put a line into
a session that runs. `bark-codex` does, with `codex queue`, unless its user has turned that off. `bark-agy` does, with
`agy agentapi`, when its user has turned that on.

An agent program that can run something of the extension while its session is idle needs none of this: `bark-pi wait` waits at
the node as the hook of Claude Code does, and `bark-pi unread` says before a prompt what waits. Of `bark-pi wake --ask` only a 3 counts: the user of pi has turned waking off, and
bark says at once that nothing wakes the session, until something waits for its mail again. `bark-claude wake --ask` says 3 for
a session in an editor, where its hook does not wait. In Rust, `wait_for_news` of
`bark-client` waits, `says_that_it_runs` keeps bark from saying that nothing does, and `Switch` there keeps whether the user
wants it.

After the first tool call of a session, its `bark mcp` asks the extension of its agent program whether it wakes sessions, with
`wake --ask`. When mail comes, it has the extension wake the session, with `wake`. What bark does depends on how they end:

| Ends with | `wake --ask` | `wake` |
|---|---|---|
| 0 | It wakes sessions. `bark mcp` waits at the node for mail, and `who` tells other sessions that a message wakes this one | The session was told. bark does not wake it again before it has listed its inbox: until then it knows that there is mail |
| 3 | It would, but its user turned that off, or what wakes the others does not run in this session. bark asks no more | The same |
| 5 | Not yet. bark asks again after a later tool call, at most once a minute | Not now. bark starts `wake` again after a minute, for the same mail at most four times: see below |
| nothing in time | bark ends it, and asks again a minute later, also without a tool call. After ten times in a row it needs a later one | bark ends it. It may have told the session or not. The same as 5 |
| anything else | It does not wake sessions. bark asks no more | It could not, and that will not change by itself. The mail stays in the inbox, and only mail that comes later makes bark start `wake` again |

- **5 is for what may pass:** the extension needs something from the session first, as `bark-agy` needs to know how to reach the
  window, or the agent program did not answer it in time. On a busy computer that says nothing about the next time. Do not end
  so if you never wake: bark would start you again for as long as the session works.
- **A `wake` that ends with 5 may have started a turn all the same, so bark tries the same mail at most four times:** three
  times with a minute between them, also when the session calls nothing. Then the mail counts as told, and there is one more
  `wake` for it only if the session calls a tool later without listing its inbox. As soon as it lists, no more `wake` comes for
  that mail. New mail starts anew.
- **After a `wake` with 5, `who` says no longer that a message wakes the session.** It says so again when a later
  `wake --ask` has ended with 0, which bark starts by itself a minute after the last `wake`. When a later `wake` ends with 0,
  it says so as soon as the session has listed its inbox. When a later `wake` could not at all, bark starts `wake --ask` at once.
- **The first "no" of `wake --ask` after a `wake` with 5 is not the last word.** The agent program may be away for a moment, as
  during an update. bark asks once more a minute later, also without a tool call, and goes by what it says then.
- **A `wake` that does not start counts as 5.** An update may have taken the file away for a moment. For `wake --ask` it is a
  no: if the file does not start then either, bark asks no more in this `bark mcp`.
- **Start nothing for `--ask`, and answer at once.** Every session of the agent program asks it. bark waits 5 seconds, as for
  `--version` before it. When a signal ends `bark mcp` meanwhile, bark does not end the extension: one that hangs then runs on.
- **A session that runs does not notice that waking was turned on later.** The next one does.
- **Wake nobody before the user has said yes, and let them turn it off.** A session that is woken makes a turn, which its user
  pays for. The yes to a plan that says so is enough. A no stays when `setup --write` runs again. Off holds at once,
  also for sessions that are open: look at the switch each time that bark asks, and answer 3.
- **The session may be at work when `wake` comes.** bark does not know whether it is idle.
- **`wake` says that there is mail, and no more.** It gets no word of a message: not who wrote, and not how many there are.
  What the extension puts into the session is a fixed sentence of its own, which sends the agent to its inbox. The agent may
  read it days later, or when the inbox is empty again: the sentence must be true then too. Where it comes as the user's own
  words, it says that they are not.
- **`--thread <id>` names the conversation**, for an agent program whose tool calls say in `_meta` from which one they come,
  as those of Codex do with `threadId`. It has the form of a UUID, and comes with `wake --ask` and with `wake`. When a call
  named none, or two calls named different ones, bark does not know which conversation to wake: it does not ask the extension,
  and wakes nobody. `who` then says no longer that a message wakes the session.
- **What it starts ends with it.** When `wake` ends, with 0 too, bark ends what it left running, as far as that has not left the
  extension's group of processes. So tell the session before you end, and leave that to no helper.
- **Within 10 seconds.** Then bark ends the extension, and with it what the extension started, as for `state`. The next
  `wake` is for the same mail: **telling a session twice must do no harm.**
- **When `bark mcp` ends, bark ends the extension too,** because the agent program closed it or ended it with a signal. The mail
  then wakes the session when it comes back, so here too it may be told twice.
- **Give the agent program a limit of your own, and end with 5 when it is over.** bark cannot end the extension when `bark mcp` is killed. And start it in the
  group of the extension: bark ends that group, and what runs in another one goes on. In Rust, `tell` of `bark-client` does
  both. But when your own limit is over, it ends only the program that it started. If that is a launcher, which starts the real
  one, the real one goes on: then end that too.
- **A `bark mcp` whose extension wakes ends on `HUP`, `INT` and `TERM`,** also when it was started with one of them ignored, as
  `nohup` does. Every other one leaves the signals as they were.

## What bark makes of it

In the report, each extension has a line with its version, a line with the version of its agent program, and a part with the
other lines of `state`. The titles are the names of the files. Somebody chose such a name, so one with a word that bark does
not know is shown as `bark-***`. A number is such a word too: in a name it may be an address or a birthday.

| The extension | The report says |
|---|---|
| answers `--version` as another program would | `bark-<agent>: not an extension of bark` |
| has another number in its second line | `bark-<agent>: 0.9.0 (1a2b3c4), made for another bark` |
| does not answer `--version` in time | `bark-<agent>: does not answer` |
| is a file that everybody can write | `bark-<agent>: everybody can write this file, so it was not started` |
| fails at `state`, or does not know it | `bark-<agent>, agent program: not said`, and `` `state` failed. `` |
| prints no `agent: ` line first | `bark-<agent>, agent program: says nothing` |
| prints something else than a version after `agent: ` | `bark-<agent>, agent program: not a version` |

## What it may use

An extension in bark's repository depends on the library `bark-client` and on no other part of bark: a test checks that. It has
the requests to the node, the connection, `is_version`, and `ask`, which runs another program with nothing to read from and
with a limit of time and size, and keeps what it writes about errors apart. It answers at the latest a second and a half
after its limit of time, which is `ASK_SLACK`. With the program it ends what that started, but not what moved to another
group of processes.

`STATE_WITHIN` is the 9 seconds of `state`, and `state_fits` says whether the questions to the agent program are over
within them, each with `ASK_SLACK`: let the build fail when they are not, as the extensions here do. `same_program` says
whether a path in a file names the bark that asks, by its text or because both lead to one file, and `same_file` only
the second. `read_file` reads only what is a file, and no more than you allow: it gives an error for a longer one, never
its start, and it never waits, also when a pipe takes the place of the file. `STATE_READS` is the 4 MiB that `state` allows it. An answer of `ask` says whether its text or its errors were cut: the last line of what was kept is then not the
program's last line.

Its module `setup` has what the setups have in common: the look at the bark that `--bark` names, a change of a file that others
write too, what is said when a part of bark stays after `--remove`, and the sentences for `state`. `own` is for a file of bark's
own that the agent program loads by itself, `plugin` for more than one of them in a folder of their own, and `switch` for
whether bark may wake a session. Look there before you copy from another extension.

Its module `shown` is for every text that the extension did not write and prints among its own words: a value from a file of the
agent, the name of a folder, what the agent's program says. `said` gives it as one word, in quotes unless it is plain, with line
breaks and codes for the terminal written out, and `path` does that for a path, which it never cuts: the end names the file.
`moved_in` gives what a program printed, moved in line by line, for after a sentence that leads it in. `json` is for JSON that
the extension made itself and shows, such as hooks with the path of bark in them: `serde_json` writes out only a part of what
a terminal does not show. An error of a parser is not such a text to show: it repeats the value
that it found, so say the file and the place.

## An agent program with many sessions in one process

Some agent programs have one process for all their sessions, and start each server once for all of them or for each folder. There a
plugin of bark's in that process can start a program for each session, which stands for the session: `bark-<agent> session`. It starts
`bark mcp` below itself, so the session has a mailbox of its own, and it waits for mail. `bark-opencode` and `bark-hermes` do it so. In
bark's repository all of this is in `bark_client`: `session::session`, `session::tools` and `waits`.

The plugin starts it in the folder of the session, with the two variables above, and with pipes for its input and output. When the plugin
closes the input, or is gone, all of it ends. The plugin has to start it itself, in the process that lasts as long as the agent program, and
not through a shell or a helper that runs on: bark compares who started the last one and the next one of a session. Each side writes one
JSON object in each line, and passes over keys and lines that it does not know.

**The first line of both is `{"version":1}`.** Who reads another version there does nothing and ends. The plugin may add `"wakes":false` for
a session that it will not wake: then others hear at once that nothing wakes it, until the first `{"wait":true}`. bark's server has it in `BARK_WAKES`.
`session` also sets `BARK_SESSION_STARTER` for it: the process that started `session`, as `{"pid":42,"started":1234}`. It says that this
server is there for that one session alone. Set it for no other server.

| The plugin writes | What it means |
|---|---|
| `{"call":7,"tool":"inbox","input":{}}` | The session calls this tool of bark. The numbers are the plugin's, each once |
| `{"cancel":7}` | The session does not want that any more. No answer comes then, or one that is too late |
| `{"wait":true}` | The session is idle and may be woken. `false`: not now, for whatever reason |
| `{"wait":false,"turn":true}` | A turn has begun that bark did not start |
| `{"prompt":7}` | The user has sent a prompt: what is there to say before it? The numbers are those of the calls |
| `{"told":3}` | The session has line 3. Only then the mail counts as told |
| `{"told":3,"failed":true}` | The session could not be given that line |

| `session` writes | What it means |
|---|---|
| `{"answer":7,"text":"…"}` | What the tool said, with `"failed":true` if bark refused. Pass it on unchanged: `inbox` says in it who wrote the texts |
| `{"mail":3,"line":"…"}` | There is mail: start a turn with this line. Nothing waits then until the next `{"wait":true}` |
| `{"answer":7,"text":"…"}` | To a `prompt`: what the session is to hear before that, without a turn of its own. No `text` when there is nothing to say. With `"once":"…"`, which is in `text` too, if some of it is said only once, such as a new name. This comes after 5 seconds at the latest |
| `{"off":true}` | Its user has turned waking off. Nothing waits until the next `{"wait":true}` after a `false` |

- **Mail that crosses with `{"wait":false}` needs no answer.** The next wait gets it again.
- **Say `told` before the next `{"wait":true}`,** also when the turn was over sooner. After that it counts for nothing, and the same mail
  comes again.
- **After a `failed` the same mail comes again only after a minute, and after the third no more:** each time may have been a turn that
  somebody pays for. Then nothing wakes the session, and others hear so, until `"turn":true` says that it has a turn that bark did
  not start. No mail is lost by that, and none counts as told.
- **Never keep a prompt back for long.** Let it go after a second at the most. Of an answer that comes later keep only `once`, for the
  next prompt: the rest is asked anew then, and may not be true any more. Do not give it to the session at once. One that is at work
  may make a request to its model only for that line. Drop what you kept, or still wait for, when the session has got another name with
  `rename`.
- **Ask nothing at a prompt that the agent program takes in alone,** such as a queued one in OpenCode: the line would be a request to the
  model of its own. The next prompt has it.
- **`session` starts `bark-<agent> unread --session PID`** for a `prompt`: `bark_client::says_unread` does all of it. A plugin that never
  writes `prompt` needs no such command.
- **`session` starts `bark-<agent> wait`** for waking, with `--session PID`, `--conversation ID` and `--gave-up`: `bark_client::waits` does
  all of it.
- **Say `{"wait":false,"turn":true}` at the begin of each turn that bark did not start,** also when nothing waits, as in the minute
  after a `failed`: the count begins anew with it. Leave `turn` out for a turn that came from a line, or may have, and when there is
  no turn, as when no window shows the session any more. Else the count would begin anew with nobody there, and never end. The plugin
  for OpenCode cannot tell who began a turn, so it says it of each one that begins while it waits.
- **`{"wait":true}` straight after a line, without a word about that,** counts as a `failed`.
- **To start the same session again, close the input of its last process, and wait for its end, but for 12 seconds at most.** It takes up to
  10 when the node is slow. If it hangs, start the new one all the same: that has the mailbox then, with the mail in it. Also wait when the
  agent program has loaded your plugin anew meanwhile. Without the wait the new one gets another mailbox if the node is older than your
  plugin, or runs outside of the container that the agent program is in.
- **When two agent programs that run have the same session,** the second one gets a mailbox of its own, and a new one with each process that
  it starts for the session.
- **Start bark and `session` themselves, not through a daemon,** such as `docker exec` or `flatpak-spawn --host`: bark takes what started
  its server for the session, and a daemon never ends. The mailbox stays in use then until the computer starts again. Where the agent program is the
  first process of a container (its id is 1), each server that it starts counts as a session of its own.
- **Start them one after the other.** Of two that your plugin has started, the one that was started later has the mailbox. If you start them in
  threads, one may start only after you gave it up and started the next one. Then close its input without a line: `session` asks for a mailbox
  only after your first line.
- **Write no half of a character.** `JSON.stringify` writes one as `\ud83d`, bark cannot read such a line, and nobody answers the call.
  `toWellFormed()` helps.
- **When `session` ends by itself**, nobody knows whether the calls without an answer were done. Say so to the agent, with the `if_unsure`
  of the tool, which is below, and start it again, but not at once. Say the same of a
  call that you gave up after it was sent.

`bark-<agent> tools` prints what the plugin offers before there is a session, in one line, and takes no mailbox:
`{"version":1,"instructions":"…","tools":[{"name":"…","description":"…","input":{…}}]}`. `input` is a JSON schema. Give the model the
`instructions` too: they say how to take what other agents write. A tool may have two keys more:

- **`full_name`** is what the model sees, for an agent program that takes a tool under the name that the plugin gives it, such as
  `mcp__bark__inbox` in Hermes. A call always has `name`.
- **`if_unsure`** is a sentence for the model, after yours, when nobody knows whether a call of this tool was done. `inbox` has one:
  bark may have listed mail that it does not announce again.
