#!/usr/bin/env bash
# Mutation tests (cargo-mutants) on the crates that hold bark's guarantees: it breaks the code one
# small change at a time and reports each change no test noticed. By default only the code this
# branch changed against BASE (origin/main). Slow, up to some minutes a mutant.
# Extra arguments go to cargo-mutants instead of the diff, for example
# `--file crates/bark-store/src/lib.rs` to sweep one file.
#
# Capped so it shares the machine: one job, at most 2 cores and 6 GB (a user systemd scope
# where there is one). Its copy of the tree and its results go in MUTANTS_SCRATCH (default: this
# checkout's .scratch/mutants), never in /tmp, which may be RAM.
#
# Each mutant runs the tests of its crate, and then most often those of the crates that use it directly, see
# tests_for. The tests of bark itself and of its extensions are left out: they start whole programs and
# wait for minutes. What only they would notice is reported as missed, and a test nearer to it is due.
#
# The tests run with nextest, each in a process of its own, as in `make gates`. Where they share one, a test
# can fail for what another one does, and the mutant would count as caught.
#
# First the same tests run without a fault, in the same copy. If one fails, no fault is tested in that crate,
# and this says so: it would fail with each fault too, and each would count as caught. cargo-mutants has such
# a run of its own, but only with the tests of the crate itself, so it is left out. A mutant that hangs ends after
# twice the time of the first run and a minute.
#
# A wait in a test gives up after 5 s here, not after the usual 30 (BARK_TEST_DEADLINE, built into
# bark-testkit): nearly every fault that is caught is a wait that runs out. The first run has these 5 s too.
#   scripts/mutants.sh [cargo-mutants args...]
set -euo pipefail

crates=(bark-proto bark-files bark-store bark-link)

# The crates whose tests a mutant of this one runs: itself, and those with it in their Cargo.toml. bark-files has
# hundreds, and its own tests take seconds, not the minutes of those of the node.
tests_for() {
  case $1 in
    bark-proto) echo bark-proto bark-client bark-files bark-store bark-link bark-node ;;
    bark-files) echo bark-files ;;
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
scratch=$(cd "$scratch" && pwd)
copy="$scratch/copy"
# Two at once would take the copy away from each other. What fails then would count as caught.
if other=$(cat "$scratch/running" 2> /dev/null) && kill -0 "$other" 2> /dev/null; then
  echo "mutants: another run uses $scratch: process $other. Wait for it, or set MUTANTS_SCRATCH" >&2
  exit 2
fi
echo $$ > "$scratch/running"
trap 'rm -rf "$copy" "$scratch/running"' EXIT
# A killed run leaves its copy, with a full target/ of gigabytes, behind.
rm -rf "$copy"
# Nobody should take the results of an earlier run for those of this one.
for crate in "${crates[@]}"; do
  if [ -d "$scratch/$crate/mutants.out" ]; then
    rm -rf "$scratch/$crate/mutants.out.old"
    mv "$scratch/$crate/mutants.out" "$scratch/$crate/mutants.out.old"
  fi
done
export TMPDIR="$scratch"
# Otherwise the changed code would be built among the real builds.
unset CARGO_TARGET_DIR
export BARK_TEST_DEADLINE="${BARK_TEST_DEADLINE:-5}"
# In .config/nextest.toml: the nearest tests first.
export NEXTEST_PROFILE=mutants

args=("$@")
if [ ${#args[@]} -eq 0 ]; then
  # cargo-mutants finds nothing in a diff with colors or other prefixes, which the user may have set for git.
  git diff --no-ext-diff --no-color --src-prefix=a/ --dst-prefix=b/ \
    "$base"...HEAD -- "${crates[@]/#/crates/}" > "$scratch/branch.diff"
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
trap '[ -z "$child" ] || { kill "$child" 2> /dev/null; wait "$child" || true; }; exit 130' INT TERM HUP
capped() { # folder, command...
  (cd "$1" && exec "${caps[@]}" "${@:2}") &
  child=$!
  local code=0
  wait "$child" || code=$?
  child=
  return "$code"
}

# What git knows here and what is new, as it is now, and nothing that git ignores.
mkdir "$copy"
git ls-files -z --cached --others --exclude-standard | while IFS= read -r -d '' file; do
  if [ -e "$file" ] || [ -L "$file" ]; then printf '%s\0' "$file"; fi
done | tar --null -T - -cf - | tar -xf - -C "$copy"

status=0
# The worst crate counts.
ended() { if [ "$1" -gt "$status" ]; then status=$1; fi; }
for crate in "${crates[@]}"; do
  mutants=$(cargo mutants --dir "$copy" --list "--package=$crate" "${args[@]}")
  if [ -z "$mutants" ]; then
    echo "mutants: $crate: nothing to break with: ${args[*]}"
    continue
  fi
  read -ra tests <<< "$(tests_for "$crate")"

  echo "mutants: $crate: the tests of ${tests[*]}, first without a fault"
  capped "$copy" cargo nextest run --no-run "${tests[@]/#/--package=}"
  started=$SECONDS
  if ! capped "$copy" cargo nextest run --no-fail-fast "${tests[@]/#/--package=}"; then
    echo "mutants: the tests failed before any fault was put into $crate, so none was tested there. A wait" >&2
    echo "mutants: gives up after $BARK_TEST_DEADLINE s in this run: a busy machine may be the reason." >&2
    ended 4
    continue
  fi
  limit=$(((SECONDS - started) * 2 + 60))

  mkdir -p "$scratch/$crate"
  echo "mutants: $crate: at most $limit s a mutant; results go to $scratch/$crate/mutants.out (missed.txt lists the gaps)"
  code=0
  # From here, where a path among the arguments may start.
  capped "$root" cargo mutants --dir "$copy" --in-place --baseline skip "--package=$crate" \
    "${tests[@]/#/--test-package=}" --test-tool nextest --timeout "$limit" \
    --output "$scratch/$crate" "${args[@]}" || code=$?
  ended "$code"
done
exit "$status"
