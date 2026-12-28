# Install bark

## A ready-made bark

You need the archive for your computer, `SHA256SUMS` and `install.sh` from one
[release](https://github.com/slothyrulez/bark/releases), in one folder:

| Your computer | Archive |
|---|---|
| Linux, Intel or AMD | `bark-x86_64-unknown-linux-musl.tar.gz` |
| Linux, ARM | `bark-aarch64-unknown-linux-musl.tar.gz` (from 0.3.0 on, GitHub tries it before each release. We do not use it ourselves yet) |
| Mac with an Apple chip | `bark-aarch64-apple-darwin.tar.gz` |

```
sh install.sh
```

It checks that the archive is whole, tries the program, and puts it where you have a bark already, or in `~/.local/bin`.
`--to FOLDER` puts it somewhere else. Next to `bark` it puts `bark-claude`, the part for Claude Code, which bark starts by
itself, `bark-codex`, the part for [Codex](other-agents.md#add-bark), `bark-agy`, the part for
[Antigravity](other-agents.md#add-bark), `bark-pi`, the part for [pi](other-agents.md#add-bark), `bark-opencode`, the part for
[OpenCode](other-agents.md#add-bark), and `bark-hermes`, the part for [Hermes](other-agents.md#add-bark). It does not replace another program that has one of these names.
Then [set it up](../README.md#start).

**The script does not prove who made the archive.** The checksum lies next to it, so it only shows that nothing broke on the way.
From 0.3.0 on, GitHub builds the archives and signs from which commit. With [gh](https://cli.github.com), signed in to any account
of GitHub, you can check that before you run the script, here for 0.3.0:

```
gh attestation verify SHA256SUMS --repo slothyrulez/bark \
  --signer-workflow slothyrulez/bark/.github/workflows/release.yml --source-ref refs/tags/v0.3.0
sha256sum -c --ignore-missing SHA256SUMS
```

On a Mac, the second line is `shasum -a 256 -c --ignore-missing SHA256SUMS`. It must say `OK` for the archive and for
`install.sh`. Together they say that both files come from the release workflow of this repository, at the commit of that tag.
They do not say that the code is good, nor that you would get the same file if you built it yourself. Without `gh` you can still
compare the checksums, which is worth less: they come from the same place as the files.

**The program carries the list of its libraries.** With [cargo-audit](https://crates.io/crates/cargo-audit) you can look for known
security holes in it at any time: `cargo audit bin ~/.local/bin/bark`.

**On a Mac**, the program is not signed with an Apple developer account. If you loaded the files with a browser, macOS may refuse to
run it. Then allow it yourself, before you run the script: `xattr -d com.apple.quarantine bark-aarch64-apple-darwin.tar.gz`.

## From the source

```
make install
```

You need [Rust](https://rustup.rs) and a C compiler. The tools that `make doctor` names are only for working on bark.
If you have [cargo-audit](https://crates.io/crates/cargo-audit), it first looks for known vulnerabilities in the libraries, and stops
if there is one.

## Start with the computer

On Linux with systemd, the node can run as a service of yours. Then it receives messages before you open Claude Code, and systemd
starts it again after a crash. After five crashes in five minutes it gives up. What the node said before it stopped is at the end
of its log, `~/.local/share/bark/node.log`. When systemd stopped it or gave up, and errors before the node had started, are in
`journalctl --user -u bark`.

```
bark service           # show what it would do
bark service --write   # do it
bark service --remove  # take it out again
```

It starts when you log in and stops when you log out. To have it run from the start of the computer on, run once:
`loginctl enable-linger`. On a Mac, bark cannot run as a service yet.

## Update

Run `make install` again, or the script **of the new release**: take `install.sh` with the archive each time. A script from
before `bark-claude` existed installs only `bark`, and then no session is woken until you run the new one.

The script updates the folder of the `bark` that your `PATH` finds. If that one is a link, it follows the link and updates the
folder of the real file, and the link stays. It does the same in a folder that you name with `--to`. It refuses a link that leads
to nothing, in a circle, or to a file that is not named `bark`. It writes nothing beside the link: if a program of bark lies
there that is not the new one, it names it, and you remove it. A hard link to `bark` alone does not work, because bark looks for
`bark-claude` next to its own file: link both.

An older release has fewer programs. The script leaves those that it does not bring: remove them yourself.

The node of the old one runs on, and `bark status` says so. `bark restart` stops it and starts the new one, also if it runs as a
service. The sessions connect again by themselves, and no message is lost.

Then run `bark setup --write`. It renews what bark needs in your agent programs, if that has changed. Sessions that are open go
on with their old tools until you start them again, or in Claude Code run `/mcp reconnect bark` there.

If it runs as a service and you moved bark, run `bark service --write` first.

Update all paired machines together if the release says that the link has changed.

## The way back

An older bark does not open the database of a newer one. So make a copy before you update, on all paired machines. Close all
sessions first, because an open one starts the node again. With the place of your bark, if it is another one:

```
pkill -u "$USER" -fx "$HOME/.local/bin/bark node --background"
mkdir -m 700 ~/bark-before
cp -a ~/.config/bark ~/bark-before/config
cp -a ~/.local/share/bark ~/bark-before/data
cp ~/.local/bin/bark ~/bark-before/bark
```

Your keys are in it: keep it to yourself, and delete it when you do not need it any more.

To go back, take the new bark out of your agent programs, and out of systemd if it runs as a service: `bark setup --remove`,
`bark service --remove`. Then close all sessions, and on all paired machines:

```
pkill -u "$USER" -fx "$HOME/.local/bin/bark node --background"
mkdir -m 700 ~/bark-after
mv ~/.config/bark ~/bark-after/config
mv ~/.local/share/bark ~/bark-after/data
mv ~/.local/bin/bark ~/.local/bin/bark-* ~/bark-after/
cp -a ~/bark-before/config ~/.config/bark
cp -a ~/bark-before/data ~/.local/share/bark
cp ~/bark-before/bark ~/.local/bin/bark
bark setup --write
```

**bark then stands where it stood at the copy.** Messages since then are gone. One that waited for another machine is sent
again, also if it was answered in the meantime: tell your agents.

## Remove

With the place of your bark, if it is another one:

```
bark setup --remove          # out of Claude Code, Codex, Antigravity, pi, OpenCode and Hermes
bark service --remove        # if it runs as a service
pkill -u "$USER" -fx "$HOME/.local/bin/bark node --background"
rm ~/.local/bin/bark ~/.local/bin/bark-claude ~/.local/bin/bark-codex ~/.local/bin/bark-agy ~/.local/bin/bark-pi ~/.local/bin/bark-opencode ~/.local/bin/bark-hermes
```

If the first line says that something of bark is still there, mend that before you delete the programs: nothing else takes it
out.

Your messages and keys stay in `~/.local/share/bark` and `~/.config/bark`. Remove those folders too if you want them gone. The
pairings are gone with them.
