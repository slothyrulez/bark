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

**A new decoder gets a fuzz target:**

1. Add `fuzz/fuzz_targets/<name>.rs` and its `[[bin]]` in `fuzz/Cargo.toml`. Assert what must hold, not only that nothing
   panics.
2. Put real input in `fuzz/seeds/<name>/`, and have `crates/bark-proto/tests/fuzz_seeds.rs` read it.
3. Run it for an hour: `make fuzz ARGS=<name> FUZZ_SECONDS=3600`. A failing input is saved in `.scratch/fuzz/failed/`; keep
   it as a normal test with the fix.
