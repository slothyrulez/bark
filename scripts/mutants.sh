#!/usr/bin/env bash
# Mutation tests (cargo-mutants) on the crates that hold bark's guarantees: it breaks the code one
# small change at a time and reports each change no test noticed. By default only the code this
# branch changed against BASE (origin/main). Slow, one to three minutes a mutant.
# Extra arguments go to cargo-mutants instead of the diff, for example
# `--file crates/bark-store/src/lib.rs` to sweep one file.
#
# Capped so it shares the machine: one job, at most 2 cores and 6 GB (a user systemd scope
# where there is one). Its tree copies and results go in MUTANTS_SCRATCH (default: this
# checkout's .scratch/mutants), never in /tmp, which may be RAM.
#
# A mutant that hangs ends after 240 s, or after twice the unmutated run if that is longer. Too
# little time would hide a mutant that no test noticed among the timeouts. Each mutant runs the
# tests of the whole workspace: 134 s under these caps on an 8-thread laptop, of which the link's
# tests wait 94 s. The unmutated run has only the tests of the packages with mutants, so its time
# alone says too little. No fixed --timeout, which would cap that run too.
#
# A wait in a test gives up after 5 s here, not after the usual 30 (BARK_TEST_DEADLINE, built into
# bark-testkit): nearly every fault that is caught is a wait that runs out. The first run, without a
# fault, has these 5 s too. If that one fails, no fault was tested, and this says so.
#   scripts/mutants.sh [cargo-mutants args...]
set -euo pipefail

crates=(bark-proto bark-store bark-link)

root="$(cd "$(dirname "$0")/.." && pwd)"
cd "$root"
base=${BASE:-origin/main}
scratch=${MUTANTS_SCRATCH:-$root/.scratch/mutants}

if ! command -v cargo-mutants > /dev/null; then
  echo "mutants: cargo-mutants is missing; install it with: cargo install cargo-mutants --locked" >&2
  exit 2
fi
mkdir -p "$scratch"
# A killed run leaves its tree copy, a full target/ of gigabytes, behind.
rm -rf "$scratch"/cargo-mutants-*
export TMPDIR="$scratch"
# Otherwise the changed code would be built among the real builds.
unset CARGO_TARGET_DIR
export BARK_TEST_DEADLINE="${BARK_TEST_DEADLINE:-5}"

args=("$@")
if [ ${#args[@]} -eq 0 ]; then
  git diff --no-ext-diff "$base"...HEAD -- "${crates[@]/#/crates/}" > "$scratch/branch.diff"
  if [ ! -s "$scratch/branch.diff" ]; then
    echo "mutants: no change to ${crates[*]} against $base, nothing to test"
    exit 0
  fi
  args=(--in-diff "$scratch/branch.diff")
fi

run=(nice -n 19 cargo mutants "${crates[@]/#/--package=}" --test-workspace=true
  --gitignore true --jobs 1 --timeout-multiplier 2 --minimum-test-timeout 240 --output "$scratch" "${args[@]}")
# A test that is cut off leaves its nodes running, maybe in an endless loop. They would slow down the
# rest until good code times out too. No single test takes longer than 5 minutes.
nodes="^$scratch/cargo-mutants-[^/]*/target/debug/bark node"
(
  while sleep 30 && kill -0 $$ 2> /dev/null; do
    pkill -KILL -f --older 330 "$nodes" || true
  done
  pkill -KILL -f "$nodes" || true
) &> /dev/null &
echo "mutants: results go to $scratch/mutants.out (missed.txt lists the gaps)"
if command -v systemd-run > /dev/null; then
  run=(systemd-run --user --scope --quiet
    -p MemoryMax=6G -p CPUQuota=200% -p CPUWeight=1 -p IOWeight=1 "${run[@]}")
fi
# Whoever ends this script means the run.
"${run[@]}" &
trap 'kill $! 2> /dev/null' INT TERM HUP
status=0
wait $! || status=$?
if [ "$status" -eq 4 ]; then
  echo "mutants: the tests failed before any fault was put in, so none was tested. A wait gives up" >&2
  echo "mutants: after $BARK_TEST_DEADLINE s in this run: a busy machine may be the reason. Which test, and" >&2
  echo "mutants: why: $scratch/mutants.out/log/baseline.log" >&2
fi
exit "$status"
