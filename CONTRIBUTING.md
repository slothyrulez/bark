# Develop

```
make doctor   # check the tools
make hooks    # look for secrets and run the gates on every push (once per clone, and when the hook changes)
make watch    # tests on every save
make gates    # formatting, advisories, licenses, clippy, tests
make mutants  # break the changed code and see whether a test notices
make fuzz     # feed damaged input to what reads another machine's bytes (needs nightly Rust)
make boxes    # machines in Docker send messages while some are killed and cut off (BOXES=5 BOXES_SECONDS=60)
```

**Read somebody's branch before you build it, test it or push it.** Each of these runs its code. A checkout does not.

To run `cargo` itself, install `kache`, which keeps what was built, or set `RUSTC_WRAPPER=` to go without it. `make` finds out.

On Linux, one test of the installer makes the Turkish language with `localedef`, and fails where it cannot: on Debian and
Ubuntu that needs the package `locales`.

**`crates/` is bark, `extensions/` holds programs of their own** for one agent each. An extension uses only `bark-client`, and a test
checks that. `bark` starts `bark-claude`, which lies next to it, so run bark's tests with `--workspace`. With `-p bark` alone,
Cargo does not build the extensions, or leaves old ones there, and the tests that need them say so.

**Give each working copy its own target folder.** In a shared one, Cargo may run the tests or the `bark` of the other copy.

Tests named `d01_…` to `d21_…` hold a promise about messages, such as that a message is stored once even if it arrives twice. The
number is the same for all tests of one promise.

**A new command, tool, option or reason goes into [the reference](docs/reference.md)** with an example that you ran. A test fails
until its name is there. Whether the text and the examples are still right, only you can see.

**A release** is built by GitHub (`.github/workflows/release.yml`), and published by hand:

1. Raise the version in `Cargo.toml`. Run `cargo update --workspace` here and in `fuzz/`, so that both `Cargo.lock` have it too, and
   nothing else in them changes. Give the version its part in `CHANGELOG.md`. All of it goes into one pull request, the last one
   before the release.
2. After the merge, try the very commit that gets the tag. `git fetch origin && git rev-parse origin/main` gives its hash, and
   `git push origin <hash>:refs/heads/try-release/0.3.0` builds it: everything but the signing. Wait until the run is green. If none
   starts, the message of that commit may have `[skip ci]` in it, and then the tag would start none either.
3. Tag the same hash, written out, because `main` may have moved: `git tag v0.3.0 <hash>`. Before you push it,
   `git show v0.3.0:Cargo.toml | grep '^version'` must say `0.3.0`. Then `git push origin v0.3.0`.
4. When the whole run has ended, with the job `attest`, take its files into an empty folder:
   `gh run download <run> --name bark-release --dir dist`.
5. Check them there as [Install bark](docs/install.md#a-ready-made-bark) says. Then unpack each archive in a folder outside of `dist`,
   and look at its programs with `file bark*`: for Linux they must be `statically linked`, and each for the processor in the name
   of its archive. No script looks at that.
6. `gh release create v0.3.0 --draft --verify-tag dist/*`, with the part of the changelog as its text. Look at it: there are five
   files. Then publish it. A published release is locked, and takes no more files.

**Never move a tag, and never make one again on another commit:** whoever has the first one would have another bark of the same
version. If something is wrong after the tag, make a new version. If only the run failed, for example because GitHub had no Mac
free within 15 minutes, start what failed again: `gh run rerun <run> --failed`. The tag stays as it is, and the run keeps the files
of its other jobs for 5 days. All five files must come from one run, because two builds do not give the same bytes.

**A new decoder gets a fuzz target:**

1. Add `fuzz/fuzz_targets/<name>.rs` and its `[[bin]]` in `fuzz/Cargo.toml`. Assert what must hold, not only that nothing
   panics.
2. Put real input in `fuzz/seeds/<name>/`, and have `crates/bark-proto/tests/fuzz_seeds.rs` read it.
3. Run it for an hour: `make fuzz ARGS=<name> FUZZ_SECONDS=3600`. A failing input is saved in `.scratch/fuzz/failed/`; keep
   it as a normal test with the fix.
