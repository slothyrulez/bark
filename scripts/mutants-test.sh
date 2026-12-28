#!/usr/bin/env bash
# Tests for mutants.sh in a small repository of its own. First with stubs in place of cargo and
# systemd-run, so nothing is mutated or built. Then with the real ones, on crates of a few lines.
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
  for crate in ${MUTANTS-bark-proto bark-files bark-store bark-link}; do
    if [[ " $* " == *" --package=$crate "* ]]; then echo "a mutant of $crate"; fi
  done
  exit
fi
echo "cargo: $* | TMPDIR=$TMPDIR NEXTEST_PROFILE=$NEXTEST_PROFILE in $PWD"
if [[ $PWD == */copy ]]; then echo "files: $(find . -type f | sort | tr '\n' ' ')"; fi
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
mkdir -p "$scratch/copy/target" "$scratch/bark-link/mutants.out"
touch "$scratch/copy/target/left"
echo old > "$scratch/bark-link/mutants.out/caught.txt"
out=$(PATH="$stubbed" MUTANTS_SCRATCH="$scratch" BASE="$base" "$script" 2>&1)
check "a covered crate changed: only the diff is tested" has "--in-diff $scratch/branch.diff" "$out"
check "...the diff holds that crate" has "crates/bark-store/src/lib.rs" "$(cat "$scratch/branch.diff")"
check "...and no other" lacks "crates/bark/src" "$(cat "$scratch/branch.diff")"
check "...the copy that a killed run left is gone, and so is its own" test ! -e "$scratch/copy"
check "...and the results of an earlier run are put away" test ! -e "$scratch/bark-link/mutants.out"
check "...but not lost" test -s "$scratch/bark-link/mutants.out.old/caught.txt"
for setting in color.ui=always color.diff=always diff.dstPrefix=new/ diff.noprefix=true diff.mnemonicPrefix=true; do
  out=$(env GIT_CONFIG_COUNT=1 GIT_CONFIG_KEY_0="${setting%=*}" GIT_CONFIG_VALUE_0="${setting#*=}" \
    PATH="$stubbed" MUTANTS_SCRATCH="$scratch" BASE="$base" "$script" 2>&1)
  check "...and it is the same with $setting" grep -qx -- "+++ b/crates/bark-store/src/lib.rs" "$scratch/branch.diff"
done

echo ignored.txt > "$repo/.gitignore"
touch "$repo/ignored.txt" "$repo/crates/a new file"
rm "$repo/crates/bark/src/main.rs"
out=$(PATH="$stubbed" MUTANTS_SCRATCH="$scratch" "$script" --file x.rs 2>&1)
check "the copy has what is not committed" has "files: .*./crates/a new file " "$out"
check "...and not what git ignores or what is deleted" lacks "ignored.txt\|crates/bark/src" "$out"
rm "$repo/.gitignore" "$repo/ignored.txt" "$repo/crates/a new file"
git -C "$repo" checkout -q -- crates

out=$(PATH="$stubbed" MUTANTS_SCRATCH="$scratch" BASE="$base" "$script" --file x.rs 2>&1)
check "extra arguments reach cargo-mutants" has "--file x.rs" "$out"
check "...instead of the diff" lacks "--in-diff" "$out"
runs() { # crate, crates whose tests run
  local crate=$1
  shift
  check "...$crate: first its tests without a fault" has "cargo: nextest run --no-fail-fast ${*/#/--package=} |" "$out"
  check "...$crate: then the same tests for each mutant" has \
    "cargo: mutants --dir $scratch/copy --in-place --baseline skip --package=$crate ${*/#/--test-package=} --test-tool nextest " "$out"
}
runs bark-proto bark-proto bark-client bark-files bark-store bark-link bark-node
runs bark-files bark-files bark-node
runs bark-store bark-store bark-node
runs bark-link bark-link bark-node
check "...no test of bark itself or of an extension" lacks "package=bark[ -]*\(agy\|claude\|codex\|pi\)\? " "$out"
check "...with the nearest tests first" has "NEXTEST_PROFILE=mutants" "$out"
check "...the first run is where the faults are put in" has "nextest run --no-fail-fast .* in $scratch/copy$" "$out"
check "...and a mutant has its time from that run" has "--timeout 6[0-9] " "$out"
check "...inside a scope capped at 6 GB and 2 cores" has "MemoryMax=6G -p CPUQuota=200%" "$out"
check "...at the lowest priority" has "nice -n 19" "$out"
check "...with what the tests write in MUTANTS_SCRATCH" has "TMPDIR=$scratch" "$out"

run() { # settings of the stub...
  out=$(env "$@" PATH="$stubbed" MUTANTS_SCRATCH="$scratch" "$script" --file x.rs 2>&1)
  code=$?
}
run MUTANTS=bark-store
check "a crate with nothing to break: its tests do not run" lacks "test-package=bark-link" "$out"
check "...and it says so" has "mutants: bark-link: nothing to break" "$out"
check "...and those of the others do" has "cargo: mutants .*--package=bark-store " "$out"
check "...exits 0" test "$code" -eq 0
run MUTANTS=
check "nothing to break at all: runs no test" lacks "cargo:" "$out"
run FAILS='^nextest run --no-fail-fast --package=bark-store' CODE=100
check "a test fails without a fault: exits 4" test "$code" -eq 4
check "...says so" has "failed before any fault was put into bark-store" "$out"
check "...breaks nothing there" lacks "cargo: mutants .*--package=bark-store" "$out"
check "...and goes on with the next crate" has "cargo: mutants .*--package=bark-link" "$out"
run FAILS='^nextest run --no-run' CODE=101
check "the tests do not build: that is no success" test "$code" -eq 101
check "...and nothing is broken" lacks "cargo: mutants" "$out"
run FAILS='^mutants .*--package=bark-proto' CODE=2
check "a missed mutant: exits as cargo-mutants does" test "$code" -eq 2
check "...after the other crates" has "cargo: mutants .*--package=bark-link " "$out"

mkdir -p "$scratch/copy/of-the-other"
echo $$ > "$scratch/running"
run
check "another run uses the same folder: exits 2" test "$code" -eq 2
check "...says which" has "process $$" "$out"
check "...and leaves its copy alone" test -d "$scratch/copy/of-the-other"
# No process has this number: Linux and the Mac end before it.
echo 99999999 > "$scratch/running"
run
check "one that was killed does not stop the next" test "$code" -eq 0
check "...which leaves no such note" test ! -e "$scratch/running"

out=$(env -u MUTANTS_SCRATCH PATH="$stubbed" "$script" --file x.rs 2>&1)
check "by default all that goes in the checkout's .scratch/mutants" has "TMPDIR=$repo/.scratch/mutants" "$out"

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

# From here on with the real programs.
if command -v cargo-mutants > /dev/null && command -v cargo-nextest > /dev/null; then
  small="$work/small"
  mkdir -p "$small/scripts" "$small/.config"
  cp "$root/scripts/mutants.sh" "$small/scripts/"
  cp "$root/.config/nextest.toml" "$small/.config/"
  printf '[workspace]\nresolver = "3"\nmembers = ["crates/*"]\n' > "$small/Cargo.toml"
  printf '/target/\n/.scratch/\n' > "$small/.gitignore"
  for crate in bark bark-proto bark-client bark-files bark-store bark-link bark-node; do
    mkdir -p "$small/crates/$crate/src" "$small/crates/$crate/tests"
    printf '[package]\nname = "%s"\nversion = "0.0.0"\nedition = "2024"\n' "$crate" > "$small/crates/$crate/Cargo.toml"
    echo '#[test] fn passes() {}' > "$small/crates/$crate/tests/all.rs"
    touch "$small/crates/$crate/src/lib.rs"
  done
  # The settings of nextest name these.
  cp "$small/crates/bark/tests/all.rs" "$small/crates/bark/tests/opencode.rs"
  mv "$small/crates/bark/tests/all.rs" "$small/crates/bark/tests/wake.rs"
  cat > "$small/crates/bark-store/src/lib.rs" << 'EOS'
pub fn noticed() -> bool {
    true
}
pub fn unnoticed() -> bool {
    true
}
EOS
  echo '#[test] fn passes() { assert!(bark_store::noticed()); }' > "$small/crates/bark-store/tests/all.rs"
  git init -q "$small"
  real() { # the function to break
    out=$(env -u MUTANTS_SCRATCH "$small/scripts/mutants.sh" --re "replace $1 -> bool with false" 2>&1)
    code=$?
    results="$small/.scratch/mutants/bark-store/mutants.out"
  }
  real noticed
  check "a real fault that a test notices: exits 0" test "$code" -eq 0
  check "...and is listed as caught" has "replace noticed" "$(cat "$results/caught.txt")"
  real unnoticed
  check "one that no test notices: exits 2" test "$code" -eq 2
  check "...and is listed as missed" has "replace unnoticed" "$(cat "$results/missed.txt")"
  check "...and the checkout is as it was" lacks "false" "$(cat "$small/crates/bark-store/src/lib.rs")"
  # It would fail with every fault, and each would count as caught.
  echo '#[test] fn fails_in_a_copy() { assert!(!env!("CARGO_MANIFEST_DIR").contains("/.scratch/mutants/")); }' \
    > "$small/crates/bark-node/tests/all.rs"
  real unnoticed
  check "a test of the next crate that fails only in the copy: exits 4" test "$code" -eq 4
  check "...and nothing counts as caught" test ! -e "$results"
else
  echo "FAIL cargo-mutants or cargo-nextest is missing, so nothing was tried with the real ones"
  fails=$((fails + 1))
fi

if [ "$fails" -gt 0 ]; then
  echo "$fails check(s) failed"
  exit 1
fi
echo "mutants-test: all checks passed"
