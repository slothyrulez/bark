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
| `--version` | Two lines: `bark-<agent>` and its version, then `bark extension 1` | 0 |
| `state` | First `agent: ` and the version of the agent program. Then sentences of its own about how bark is set up there | 0, also when the agent program is not installed |
| `setup` | What bark needs in the agent program, or that nothing is missing. It changes nothing | 0, 3 or 4, or 1 with the reason on stderr: see below |
| `setup --write` | What it changed, or that nothing had to | 0, or 1 with the reason on stderr |
| `setup --remove` | What it took out, or that there was nothing | 0, or 1 with the reason on stderr |

An extension may have more commands. `bark setup <agent>` starts `bark-<agent> --bark … setup`, with `--write` or `--remove` if
it has one, after it has asked that file for `--version`. `bark setup` without a name and `bark hook` start `bark-claude`,
without asking first. For `bark hook`, and for `setup` with `--write` or `--remove`, the extension takes bark's place as the same
process, so what Claude Code writes to a hook and the hook's exit code pass as they are. `setup` alone runs as a child of bark.

## `--version` comes first

The folder next to bark is often one that other programs are in too, and one of them may be called `bark-something`. So the
first thing bark asks a file is `--version`, with no other argument: the one question that every program knows, and no path of
yours in it. Only when the answer is these two lines and nothing else, and the program ends with 0, does bark ask it anything
else:

```
$ bark-codex --version
bark-codex 0.2.0 (1a2b3c4)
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

bark asks every extension what it would do, before it asks its user. So how `setup` ends, without `--write` or `--remove`, says
which of four it is, and bark does not have to read the sentences:

| Exit code | What it means | What it prints |
|---|---|---|
| 0 | `--write` would change something | The plan, on stdout |
| 3 | Nothing to do: all is there already | One sentence on stdout, such as `bark is already in Codex.` |
| 4 | The extension does not find its agent program | One sentence on stdout. It is no fault |
| 1 | It cannot say, or `--write` would refuse | The reason on stderr, nothing on stdout |

- **What is shown is what `--write` does.** Whatever `--write` would refuse before it changes anything, `setup` alone refuses
  too, with 1: an entry that somebody else made, a file that it cannot read. Nobody shall say yes to a plan that then fails.
- **3 also when somebody turned bark off there** and setup would not turn it on. The sentence says so.
- **4 comes before all else**, whatever the files of the agent program hold: bark then asks and writes nothing there. And
  only here: with `--write` or `--remove` a missing agent program is a fault, and ends with 1 as every other one.
- **4 says what was looked for**, such as that `codex` is not on the PATH, and not that the agent program is not installed:
  somebody may start theirs in another way.
- **Say in the plan what `--write` will complain about after it has written**, such as that Claude Code has all hooks turned
  off.
- **Within 10 seconds, and in at most 16 KiB.** bark ends an extension that takes longer. A plan that is longer counts as 1:
  nobody says yes to a plan that was cut.
- **Not 2.** A program gives that for a command line that it does not know.
- **`bark setup` itself ends with 0** for 0, 3 and 4. The numbers are for bark.

In bark's repository they are `bark_client::NOTHING_TO_DO` and `bark_client::NOT_INSTALLED`.

## `state`

`bark report` asks for it, and puts it in a file that people send to others. So:

- **The first line is `agent: ` and a version**, such as `2.1.7`, in the form that `<version>` has above. If there is none,
  exactly one of `not found`, `does not start`, `does not answer`, `says nothing`. Then no more lines are needed.
- **Take the version from the line that the agent program has for it, as a whole**, such as `codex-cli 0.180.0`, and not the
  first number in what it prints: that may be an address. bark looks at it again, and shows anything else as `not a version`.
- **The other lines are fixed sentences of the extension**, such as `Server: starts this bark`. No value from a settings file,
  no text that the agent program printed, no path, no address, no token. bark replaces every word that it does not know by
  `***`, and takes out what a terminal would not show as it is. But the extension is the one that knows what is private there.
- **At most 20 lines of 200 characters.** bark cuts the rest. It reads 16 KiB at most, and a last line that ends there
  without its line end is not shown: its start could read as something else.
- **Within 9 seconds.** The extension asks its agent program with limits of its own, and ends it when they are over. bark
  waits 10 seconds for `state` and 5 for `--version`. Then it ends the extension, and with it what the extension started,
  as far as that has not left the extension's group of processes.
- **bark must know the words.** It has a list of the words of its own texts. An extension that comes with bark adds the words
  of its sentences there, and the name of its agent, and a test shows that none of them is hidden.

An example, from `bark-codex`:

```
$ bark-codex state
agent: 0.180.0
Server: missing
```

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
with a limit of time and size, and keeps what it writes about errors apart. It answers at the latest two seconds after its
limit of time. With the program it ends what that started, but not what moved to another group of processes.

Its module `shown` is for every text that the extension did not write and prints among its own words: a value from a file of the
agent, the name of a folder, what the agent's program says. `said` gives it as one word, in quotes unless it is plain, with line
breaks and codes for the terminal written out, and `path` does that for a path, which it never cuts: the end names the file.
`moved_in` gives what a program printed, moved in line by line, for after a sentence that leads it in. `json` is for JSON that
the extension made itself and shows, such as hooks with the path of bark in them: `serde_json` writes out only a part of what
a terminal does not show. An error of a parser is not such a text to show: it repeats the value
that it found, so say the file and the place.
