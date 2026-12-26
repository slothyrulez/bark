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
Cargo does not build the other one, or leaves an old one there, and the tests that need it say so.

**Give each working copy its own target folder.** In a shared one, Cargo may run the tests or the `bark` of the other copy.

Tests named `d01_…` to `d21_…` hold a promise about messages, such as that a message is stored once even if it arrives twice. The
number is the same for all tests of one promise.

**A new command, tool, option or reason goes into [the reference](docs/reference.md)** with an example that you ran. A test fails
until its name is there. Whether the text and the examples are still right, only you can see.

**A release** is built by GitHub (`.github/workflows/release.yml`), and published by hand:

1. Raise the version in `Cargo.toml`, build once, so that `Cargo.lock` has it too, and give it its part in `CHANGELOG.md`. All three
   go into one pull request. To try the workflow, push a branch `try-release/<name>`: it does everything but sign.
2. After the merge, tag `main` as GitHub has it, not what is checked out, and look at it before you push it:
   `git fetch origin && git tag v0.3.0 origin/main && git show --stat v0.3.0`, then `git push origin v0.3.0`.
3. When the whole run has ended, with the job `attest`, take its files into an empty folder:
   `gh run download <run> --name bark-release --dir dist`.
4. Check them there as [Install bark](docs/install.md#a-ready-made-bark) says.
5. `gh release create v0.3.0 --draft --verify-tag dist/*`, with the part of the changelog as its text. Look at it: there are five
   files. Then publish it. A published release is locked, and takes no more files.

**Never move a tag, and never make one again on another commit:** whoever has the first one would have another bark of the same
version. If something is wrong after the tag, make a new version. If only the run failed, start it again. All five files must
come from one run, because two builds do not give the same bytes.

**A new decoder gets a fuzz target:**

1. Add `fuzz/fuzz_targets/<name>.rs` and its `[[bin]]` in `fuzz/Cargo.toml`. Assert what must hold, not only that nothing
   panics.
2. Put real input in `fuzz/seeds/<name>/`, and have `crates/bark-proto/tests/fuzz_seeds.rs` read it.
3. Run it for an hour: `make fuzz ARGS=<name> FUZZ_SECONDS=3600`. A failing input is saved in `.scratch/fuzz/failed/`; keep
   it as a normal test with the fix.
