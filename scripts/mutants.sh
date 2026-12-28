#!/usr/bin/env bash
# Mutation tests (cargo-mutants) on the crates that hold bark's guarantees: it breaks the code one
# small change at a time and reports each change no test noticed. By default only the code this
# branch changed against BASE (origin/main). Slow, up to some minutes a mutant.
# Extra arguments go to cargo-mutants instead of the diff, for example
# `--file crates/bark-store/src/lib.rs` to sweep one file.
#
# Capped so it shares the machine: one job, at most 2 cores and 6 GB (a user systemd scope
# where there is one). Its tree copies and results go in MUTANTS_SCRATCH (default: this
# checkout's .scratch/mutants), never in /tmp, which may be RAM.
#
# Each mutant runs the tests of its crate, and then those of the crates that use it directly, see
# tests_for. The tests of bark itself and of its extensions are left out: they start whole programs and
# wait for minutes. What only they would notice is reported as missed, and a test nearer to it is due.
#
# The tests run with nextest, each in a process of its own, as in `make gates`. Where they share one, a test
# can fail for what another one does, and the mutant would count as caught.
#
# First the same tests run here without a fault. If one fails, no fault is tested, and this says so.
# cargo-mutants has such a run too, but only with the tests of the crate itself. A mutant that hangs ends
# after twice the time of the first run and a minute.
#
# A wait in a test gives up after 5 s here, not after the usual 30 (BARK_TEST_DEADLINE, built into
# bark-testkit): nearly every fault that is caught is a wait that runs out. The first run has these 5 s too.
#   scripts/mutants.sh [cargo-mutants args...]
set -euo pipefail

crates=(bark-proto bark-store bark-link)

# The crates whose tests a mutant of this one runs: itself, and those with it in their Cargo.toml.
tests_for() {
  case $1 in
    bark-proto) echo bark-proto bark-client bark-store bark-link bark-node ;;
    bark-store) echo bark-store bark-node ;;
    bark-link) echo bark-link bark-node ;;
  esac
}

root="$(cd "$(dirname "$0")/.." && pwd)"
cd "$root"
base=${BASE:-origin/main}
scratch=${MUTANTS_SCRATCH:-$root/.scratch/mutants}

for tool in cargo-mutants cargo-nextest; do
  if ! command -v "$tool" > /dev/null; then
    echo "mutants: $tool is missing; install it with: cargo install $tool --locked" >&2
    exit 2
  fi
done
mkdir -p "$scratch"
# A killed run leaves its tree copy, a full target/ of gigabytes, behind.
rm -rf "$scratch"/cargo-mutants-*
export TMPDIR="$scratch"
# Otherwise the changed code would be built among the real builds.
unset CARGO_TARGET_DIR
export BARK_TEST_DEADLINE="${BARK_TEST_DEADLINE:-5}"
# In .config/nextest.toml: the nearest tests first.
export NEXTEST_PROFILE=mutants

args=("$@")
if [ ${#args[@]} -eq 0 ]; then
  git diff --no-ext-diff "$base"...HEAD -- "${crates[@]/#/crates/}" > "$scratch/branch.diff"
  if [ ! -s "$scratch/branch.diff" ]; then
    echo "mutants: no change to ${crates[*]} against $base, nothing to test"
    exit 0
  fi
  args=(--in-diff "$scratch/branch.diff")
fi

caps=(nice -n 19)
if command -v systemd-run > /dev/null; then
  caps=(systemd-run --user --scope --quiet
    -p MemoryMax=6G -p CPUQuota=200% -p CPUWeight=1 -p IOWeight=1 "${caps[@]}")
fi
child=
# Whoever ends this script means what it runs.
trap '[ -z "$child" ] || kill "$child" 2> /dev/null; exit 130' INT TERM HUP
capped() {
  "${caps[@]}" "$@" &
  child=$!
  local code=0
  wait "$child" || code=$?
  child=
  return "$code"
}

status=0
tested=0
for crate in "${crates[@]}"; do
  mutants=$(cargo mutants --list "--package=$crate" "${args[@]}")
  if [ -z "$mutants" ]; then continue; fi
  tested=1
  read -ra tests <<< "$(tests_for "$crate")"

  echo "mutants: $crate: the tests of ${tests[*]}, first without a fault"
  capped cargo nextest run --no-run "${tests[@]/#/--package=}"
  started=$SECONDS
  if ! capped cargo nextest run --no-fail-fast "${tests[@]/#/--package=}"; then
    echo "mutants: the tests failed before any fault was put into $crate, so none was tested there. A wait" >&2
    echo "mutants: gives up after $BARK_TEST_DEADLINE s in this run: a busy machine may be the reason." >&2
    exit 4
  fi
  limit=$(((SECONDS - started) * 2 + 60))

  mkdir -p "$scratch/$crate"
  echo "mutants: $crate: at most $limit s a mutant; results go to $scratch/$crate/mutants.out (missed.txt lists the gaps)"
  code=0
  capped cargo mutants "--package=$crate" "${tests[@]/#/--test-package=}" --test-tool nextest \
    --gitignore true --jobs 1 --timeout "$limit" --output "$scratch/$crate" "${args[@]}" || code=$?
  if [ "$code" -eq 4 ]; then
    echo "mutants: the tests of $crate failed in the copy of this checkout, and not here. Why:" >&2
    echo "mutants: $scratch/$crate/mutants.out/log/baseline.log" >&2
  fi
  # Go on with the other crates. The worst one counts.
  if [ "$code" -gt "$status" ]; then status=$code; fi
done
if [ "$tested" -eq 0 ]; then
  echo "mutants: there is nothing to break in ${crates[*]} with: ${args[*]}"
fi
exit "$status"
