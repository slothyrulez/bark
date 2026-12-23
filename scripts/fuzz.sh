#!/usr/bin/env bash
# Fuzzing (cargo-fuzz) of the code that reads another machine's bytes: damaged and random input,
# looking for panics, hangs and large memory use. Runs every target, or the ones named, for
# FUZZ_SECONDS each (default 60). Needs a nightly compiler.
#
# Capped like mutants.sh: at most 2 cores and 6 GB. What it learns stays in .scratch/fuzz/corpus,
# so the next run goes on from there. An input that fails is saved in .scratch/fuzz/failed.
#   scripts/fuzz.sh [target...]
set -euo pipefail

cd "$(dirname "$0")/.."
scratch=$PWD/.scratch/fuzz
seconds=${FUZZ_SECONDS:-60}

if ! command -v cargo-fuzz > /dev/null; then
  echo "fuzz: cargo-fuzz is missing; install it with: cargo install cargo-fuzz --locked" >&2
  exit 2
fi

capped=(nice -n 19)
if command -v systemd-run > /dev/null; then
  capped=(systemd-run --user --scope --quiet
    -p MemoryMax=6G -p CPUQuota=200% -p CPUWeight=1 -p IOWeight=1 nice -n 19)
fi

targets=("$@")
if [ ${#targets[@]} -eq 0 ]; then
  # Not read straight from the command: its failure would pass for "no targets".
  list=$(cargo +nightly fuzz list)
  mapfile -t targets <<< "$list"
fi
# Built first: the fuzzer counts the time since its command started, the build included.
for target in "${targets[@]}"; do
  "${capped[@]}" cargo +nightly fuzz build --target-dir target/fuzz "$target"
done
for target in "${targets[@]}"; do
  mkdir -p "$scratch/corpus/$target" "$scratch/failed/$target"
  echo "fuzz: $target for $seconds s"
  # One input may be as long as the longest frame and take 5 s, one allocation 64 MB and the whole process 1 GB.
  # Looking up the names of new functions (print_funcs) takes most of the time, so it is off.
  "${capped[@]}" cargo +nightly fuzz run --target-dir target/fuzz "$target" \
    "$scratch/corpus/$target" "fuzz/seeds/$target" -- \
    -max_total_time="$seconds" -max_len=2097200 -dict=fuzz/words.dict \
    -timeout=5 -malloc_limit_mb=64 -rss_limit_mb=1024 \
    -artifact_prefix="$scratch/failed/$target/" -print_final_stats=1 -print_funcs=0
done
echo "fuzz: nothing found"
