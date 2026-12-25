# Extensions

bark passes messages. What it has to know about one agent program, such as Claude Code or Codex, is in a program of its own: an
extension. `bark-claude` and `bark-codex` come with bark. This page says what bark expects of one, for whoever writes another.

## Where it lies and what it is called

- **Next to `bark`, in the same folder.** When `bark` is started through a link, also next to the real file. bark never looks
  for an extension on the `PATH`.
- **`bark-<agent>`**, where `<agent>` is small letters and digits, in parts with `-` between them: `bark-claude`,
  `bark-open-code`. The installer takes a program with such a name from the archive and no other.
- **A file that can be run, and that not everybody can write.** `bark report` does not start one that is open to all.

## What it answers

bark starts an extension with nothing to read from, and with `--bark` and the full path of the bark that asks before the
command: `bark-<agent> --bark /home/you/.local/bin/bark state`. Only `--version` comes without it.

| Command | What it prints | Exit code |
|---|---|---|
| `--version` | One line: `bark-<agent>`, its version, and the commit in brackets if it was built with one. `bark-codex 0.2.0 (1a2b3c4)` | 0 |
| `state` | First `agent: ` and the version of the agent program. Then sentences of its own about how bark is set up there | 0, also when the agent program is not installed |
| `setup` | What bark needs in the agent program. It changes nothing | 0 |
| `setup --write` | What it changed, or that nothing had to | 0, or 1 with the reason on stderr |
| `setup --remove` | What it took out, or that there was nothing | 0, or 1 with the reason on stderr |

An extension may have more commands. bark hands `bark setup` and `bark hook` over to `bark-claude`, which takes its place as the
same process, so what Claude Code writes to a hook and the hook's exit code pass as they are.

## `--version` comes first

The folder next to bark is often one that other programs are in too, and one of them may be called `bark-something`. So the
first thing bark asks a file is `--version`, with no other argument: the one question that every program knows, and no path of
yours in it. Only when the whole answer is `bark-<agent> <version>` or `bark-<agent> <version> (<commit>)`, and the program ends
with 0, does bark ask it anything else.

- `<version>` is digits and dots. Before a release it may go on with `-` and small letters, digits and dots, as in `0.3.0-rc.1`.
- `<commit>` is digits and the letters a to f, with `-dirty` after them if it was built from changed files.

## `state`

`bark report` asks for it, and puts it in a file that people send to others. So:

- **The first line is `agent: ` and a version**: digits and dots, such as `2.1.7`. If there is none, exactly one of `not found`,
  `does not start`, `does not answer`, `says nothing`. Then no more lines are needed.
- **The other lines are fixed sentences of the extension**, such as `Server: starts this bark`. No value from a settings file,
  no text that the agent program printed, no path, no address, no token. bark replaces every word that it does not know by
  `***`, and takes out what a terminal would not show as it is. But the extension is the one that knows what is private there.
- **At most 20 lines of 200 characters.** bark cuts the rest.
- **Within 8 seconds.** The extension asks its agent program with limits of its own, and ends it with all that it started.
  bark waits 10 seconds for `state` and 5 for `--version`, then ends the extension the same way.
- **bark must know the words.** It has a list of the words of its own texts. An extension that comes with bark adds the words
  of its sentences there, and a test shows that none of them is hidden.

An example, from `bark-codex`:

```
$ bark-codex state
agent: 0.180.0
Server: missing
```

## What bark makes of it

In the report, each extension has a line with its version, a line with the version of its agent program, and a part with the
other lines of `state`. The titles are the names of the files.

| The extension | The report says |
|---|---|
| answers `--version` as another program would | `bark-<agent>: not an extension of bark` |
| does not answer `--version` in time | `bark-<agent>: does not answer` |
| is a file that everybody can write | `bark-<agent>: everybody can write this file, so it was not started` |
| fails at `state`, or does not know it | `bark-<agent>, agent program: not said`, and `` `state` failed. `` |
| prints no `agent: ` line first | `bark-<agent>, agent program: says nothing` |

## What it may use

An extension in bark's repository depends on the library `bark-client` and on no other part of bark: a test checks that. It has
the requests to the node, the connection, and `ask`, which runs another program with a limit of time and size and keeps what
it writes about errors apart.
