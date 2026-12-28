#!/usr/bin/env bash
# Tests for mutants.sh in a small repository of its own, with stubs in place of cargo and
# systemd-run, so nothing is mutated or built.
#   scripts/mutants-test.sh
set -u

root="$(cd "$(dirname "$0")/.." && pwd)"
mkdir -p "$root/.scratch"
work=$(mktemp -d "$root/.scratch/mutants-test.XXXXXX")
fails=0
trap 'rm -rf "$work"' EXIT

check() { # name, command...
  local name=$1
  shift
  if "$@"; then echo "ok   $name"; else echo "FAIL $name"; fails=$((fails + 1)); fi
}
has() { grep -q -- "$1" <<< "$2"; }
lacks() { ! grep -q -- "$1" <<< "$2"; }

# Stubs: cargo prints its arguments and what it got in the environment. It fails for the arguments that match
# FAILS, with the code CODE, and finds a mutant only in the crates in MUTANTS. systemd-run says it ran, then runs
# the command after its options; cargo-mutants and cargo-nextest only have to exist.
bin="$work/bin"
mkdir -p "$bin"
cat > "$bin/cargo" << 'EOS'
#!/bin/bash
if [[ "$*" == *--list* ]]; then
  for crate in ${MUTANTS-bark-proto bark-store bark-link}; do
    if [[ " $* " == *" --package=$crate "* ]]; then echo "a mutant of $crate"; fi
  done
  exit
fi
echo "cargo: $* | TMPDIR=$TMPDIR NEXTEST_PROFILE=$NEXTEST_PROFILE"
if [[ -n ${FAILS-} && "$*" =~ $FAILS ]]; then exit "$CODE"; fi
EOS
printf '#!/bin/bash\necho "scope: $*"\nwhile [[ $1 == -* ]]; do if [[ $1 == -p ]]; then shift 2; else shift; fi; done\nexec "$@"\n' > "$bin/systemd-run"
printf '#!/bin/bash\n' > "$bin/cargo-mutants"
cp "$bin/cargo-mutants" "$bin/cargo-nextest"
chmod +x "$bin"/*
stubbed="$bin:$PATH"
scratch="$work/scratch"

# A repository with one commit as the base.
repo="$work/repo"
mkdir -p "$repo/scripts" "$repo/crates/bark-store/src" "$repo/crates/bark/src"
cp "$root/scripts/mutants.sh" "$repo/scripts/"
script="$repo/scripts/mutants.sh"
commit() {
  git -C "$repo" add crates
  git -C "$repo" -c user.name=test -c user.email=test@localhost -c commit.gpgsign=false \
    -c core.hooksPath=/dev/null commit -q -m "$1"
}
git init -q -b main "$repo"
echo one > "$repo/crates/bark-store/src/lib.rs"
echo one > "$repo/crates/bark/src/main.rs"
commit base
base=$(git -C "$repo" rev-parse HEAD)

echo two > "$repo/crates/bark/src/main.rs"
commit "another crate"
out=$(PATH="$stubbed" MUTANTS_SCRATCH="$scratch" BASE="$base" "$script" 2>&1)
code=$?
check "only another crate changed: says so" has "nothing to test" "$out"
check "...exits 0" test "$code" -eq 0
check "...and does not call cargo" lacks "cargo:" "$out"

echo two > "$repo/crates/bark-store/src/lib.rs"
commit "a covered crate"
mkdir -p "$scratch/cargo-mutants-left.tmp/target"
out=$(PATH="$stubbed" MUTANTS_SCRATCH="$scratch" BASE="$base" "$script" 2>&1)
check "a covered crate changed: only the diff is tested" has "--in-diff $scratch/branch.diff" "$out"
check "...the diff holds that crate" has "crates/bark-store/src/lib.rs" "$(cat "$scratch/branch.diff")"
check "...and no other" lacks "crates/bark/src" "$(cat "$scratch/branch.diff")"
check "...and a tree copy a killed run left is gone" test ! -e "$scratch/cargo-mutants-left.tmp"

out=$(PATH="$stubbed" MUTANTS_SCRATCH="$scratch" BASE="$base" "$script" --file x.rs 2>&1)
check "extra arguments reach cargo-mutants" has "--file x.rs" "$out"
check "...instead of the diff" lacks "--in-diff" "$out"
runs() { # crate, crates whose tests run
  local crate=$1
  shift
  check "...$crate: first its tests without a fault" has "cargo: nextest run --no-fail-fast ${*/#/--package=} |" "$out"
  check "...$crate: then the same tests for each mutant" has \
    "cargo: mutants --package=$crate ${*/#/--test-package=} --test-tool nextest " "$out"
}
runs bark-proto bark-proto bark-client bark-store bark-link bark-node
runs bark-store bark-store bark-node
runs bark-link bark-link bark-node
check "...no test of bark itself or of an extension" lacks "package=bark[ -]*\(agy\|claude\|codex\|pi\)\? " "$out"
check "...with the nearest tests first" has "NEXTEST_PROFILE=mutants" "$out"
check "...one job, and time for a mutant from the first run" has "--jobs 1 --timeout 6[0-9] " "$out"
check "...copying without ignored files" has "--gitignore true" "$out"
check "...inside a scope capped at 6 GB and 2 cores" has "MemoryMax=6G -p CPUQuota=200%" "$out"
check "...at the lowest priority" has "nice -n 19" "$out"
check "...with its copies in MUTANTS_SCRATCH" has "TMPDIR=$scratch" "$out"

run() { # settings of the stub...
  out=$(env "$@" PATH="$stubbed" MUTANTS_SCRATCH="$scratch" "$script" --file x.rs 2>&1)
  code=$?
}
run MUTANTS=bark-store
check "a crate with nothing to break: its tests do not run" lacks "test-package=bark-link" "$out"
check "...and those of the others do" has "mutants --package=bark-store " "$out"
check "...exits 0" test "$code" -eq 0
run MUTANTS=
check "nothing to break at all: says so" has "nothing to break" "$out"
check "...and runs no test" lacks "cargo:" "$out"
run FAILS='^nextest run --no-fail-fast --package=bark-store' CODE=100
check "a test fails without a fault: exits 4" test "$code" -eq 4
check "...says so" has "failed before any fault was put into bark-store" "$out"
check "...and breaks nothing there" lacks "mutants --package=bark-store" "$out"
run FAILS='^nextest run --no-run' CODE=101
check "the tests do not build: that is no success" test "$code" -eq 101
check "...and nothing is broken" lacks "cargo: mutants" "$out"
run FAILS='^mutants --package=bark-proto' CODE=2
check "a missed mutant: exits as cargo-mutants does" test "$code" -eq 2
check "...after the other crates" has "mutants --package=bark-link " "$out"
run FAILS='^mutants --package=bark-link' CODE=4
check "the tests fail only in the copy: says so" has "failed in the copy" "$out"

out=$(env -u MUTANTS_SCRATCH PATH="$stubbed" "$script" --file x.rs 2>&1)
check "by default the copies go in the checkout's .scratch/mutants" has "TMPDIR=$repo/.scratch/mutants" "$out"

bare="$work/bare"
mkdir -p "$bare"
ln -s "$(command -v git)" "$bare/git"
ln -s "$(command -v dirname)" "$bare/dirname"
out=$(PATH="$bare" /bin/bash "$script" 2>&1)
code=$?
check "without cargo-mutants: exits 2" test "$code" -eq 2
check "...and names the install command" has "cargo install cargo-mutants --locked" "$out"
ln -s "$bin/cargo-mutants" "$bare/cargo-mutants"
out=$(PATH="$bare" /bin/bash "$script" 2>&1)
check "without cargo-nextest: names that one" has "cargo install cargo-nextest --locked" "$out"

if [ "$fails" -gt 0 ]; then
  echo "$fails check(s) failed"
  exit 1
fi
echo "mutants-test: all checks passed"
