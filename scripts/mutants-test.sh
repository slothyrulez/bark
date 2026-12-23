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

# Stubs: cargo prints its arguments and the TMPDIR it got; systemd-run says it ran, then runs
# the command after its options; cargo-mutants only has to exist.
bin="$work/bin"
mkdir -p "$bin"
printf '#!/bin/bash\necho "cargo: $* | TMPDIR=$TMPDIR"\n' > "$bin/cargo"
printf '#!/bin/bash\necho "scope: $*"\nwhile [[ $1 == -* ]]; do if [[ $1 == -p ]]; then shift 2; else shift; fi; done\nexec "$@"\n' > "$bin/systemd-run"
printf '#!/bin/bash\n' > "$bin/cargo-mutants"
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
for crate in bark-proto bark-store bark-link; do
  check "...with $crate covered" has "--package=$crate " "$out"
done
check "...one job, each mutant timed from the unmutated run" has "--jobs 1 --timeout-multiplier 2" "$out"
check "...but with time for all tests, because the unmutated run has only some" has "--minimum-test-timeout 240 " "$out"
check "...and no fixed timeout, which would cap the unmutated run too" lacks "--timeout [0-9]" "$out"
check "...copying without ignored files" has "--gitignore true" "$out"
check "...inside a scope capped at 6 GB and 2 cores" has "MemoryMax=6G -p CPUQuota=200%" "$out"
check "...at the lowest priority" has "nice -n 19" "$out"
check "...with its copies in MUTANTS_SCRATCH" has "TMPDIR=$scratch" "$out"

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

if [ "$fails" -gt 0 ]; then
  echo "$fails check(s) failed"
  exit 1
fi
echo "mutants-test: all checks passed"
