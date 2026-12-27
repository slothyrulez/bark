#!/usr/bin/env bash
# Tests for end-nodes.sh in a small checkout of its own, with stand-ins for Cargo, for the tests and for bark, so nothing is
# built. Every node that it starts is one of these.
#   scripts/end-nodes-test.sh
# SHELL_UNDER_TEST="/path/to/an/older/bash" runs the script with another bash.
set -u

root="$(cd "$(dirname "$0")/.." && pwd)"
mkdir -p "$root/.scratch"
work=$(mktemp -d "$root/.scratch/end-nodes-test.XXXXXX")
work=$(cd "$work" && pwd -P)
fails=0
nodes=()
ps=$(command -v ps)
trap 'kill -KILL ${nodes[@]+"${nodes[@]}"} 2>/dev/null; rm -rf "$work"' EXIT

check() { # name, command...
  local name=$1
  shift
  if "$@"; then echo "ok   $name"; else echo "FAIL $name"; fails=$((fails + 1)); fi
}
not() { ! "$@"; }
runs() { [[ $("$ps" -o stat= -p "$1" 2>/dev/null) == [!Z]* ]]; }
gone() { # soon
  for _ in $(seq 50); do
    runs "$1" || return 0
    sleep 0.1
  done
  return 1
}

# Cargo only says where it builds.
mkdir -p "$work/bin" "$work/repo/scripts" "$work/target/debug" "$work/target/tmp/a b" "$work/target-2/debug" "$work/away"
printf '#!/bin/bash\nprintf %%s "$SAYS"\n' > "$work/bin/cargo"
# Whatever is wrong with the script, it sees no other process than those of this test, and so ends none.
printf '#!/bin/bash\n%s "$@" | grep -F "%s"\n' "$ps" "$work/" > "$work/bin/ps"
chmod +x "$work/bin/cargo" "$work/bin/ps"
cp "$root/scripts/end-nodes.sh" "$work/repo/scripts/"
export PATH="$work/bin:$PATH" SAYS="{\"packages\":[],\"target_directory\":\"$work/target\",\"version\":1}"
read -ra shell <<< "${SHELL_UNDER_TEST:-bash}"
script=("${shell[@]}" "$work/repo/scripts/end-nodes.sh")

# A node is a bash with that name, which finds a file `node` where it starts and waits in it for ever.
mkfifo "$work/never"
printf 'read -r _ <> "%s"\n' "$work/never" > "$work/away/node"
start() { # program, arguments: sets $node, when it runs
  [[ -e $1 ]] || cp "$(command -v bash)" "$1"
  (cd "$work/away" && exec "$@") </dev/null >/dev/null 2>&1 &
  node=$!
  nodes+=("$node")
  disown "$node"
  until [[ $(ps -ww -o command= -p "$node") == "$*" ]]; do sleep 0.05; done
}

start "$work/target/debug/bark" node --background; built=$node
start "$work/target/tmp/a b/bark" node --background; copy=$node
start "$work/target/debug/bark" node --foreground; other_way=$node
start "$work/target-2/debug/bark" node --background; other_folder=$node
# Two that only say that they are the bark of this checkout.
cp "$work/target/debug/bark" "$work/target/debug/old"
says_so() { # program: sets $node
  (cd "$work/away" && exec -a "$work/target/debug/bark" "$1" node --background) </dev/null >/dev/null 2>&1 &
  node=$!
  nodes+=("$node")
  disown "$node"
}
says_so "$work/target/debug/old"; other_name=$node
says_so "$work/target-2/debug/bark"; liar=$node
sleep 0.3

for says in "" "{\"target_directory\":\"\"}" "{\"target_directory\":\"target\"}" "{\"target_directory\":\"/\"}" "{\"target_directory\":\"$work/none\"}"; do
  (cd "$work" && SAYS=$says "${script[@]}" true 2>/dev/null)
  check "a build folder that says nothing (${says:-no answer}) ends no node" runs "$built"
done

out=$("${script[@]}" sh -c 'read -r line; echo "read $line"; echo "with $# and $1"; exit 7' sh "a  b" <<< "this" 2>"$work/said")
code=$?
check "the exit code comes through" test "$code" -eq 7
check "...and so does what it reads, what it prints and what it is given" test "$out" = "read this
with 1 and a  b"
check "a node from the build folder is ended" gone "$built"
check "...and one from a copy there, also with a space in its path" gone "$copy"
check "...and it says which" grep -q "the node $built," "$work/said"
check "...and a node that somebody started in the foreground" runs "$other_way"
check "...and one from a folder whose name only begins the same" runs "$other_folder"
# On a Mac, `ps` shows what they say.
if [[ -d /proc/self ]]; then
  check "...also if it says that it is ours" runs "$liar"
  check "...and so does another program from the build folder" runs "$other_name"
fi

"${script[@]}" true 2>"$work/said"
code=$?
check "without a node: exits 0" test "$code" -eq 0
check "...and says nothing" test ! -s "$work/said"

start "$work/target/debug/bark" node --background; built=$node
kill -STOP "$built"
rm "$work/target/debug/bark"
"${script[@]}" false 2>/dev/null
check "a node that is stopped, and whose program was built anew, is ended" gone "$built"

start "$work/target/debug/bark" node --background; built=$node
"${script[@]}" sh -c 'kill -KILL $$' 2>/dev/null
code=$?
check "tests that are killed: their nodes are ended" gone "$built"
check "...and it is a failure" test "$code" -eq 137

# As when `make` is ended: only the script hears of it.
start "$work/target/debug/bark" node --background; built=$node
"${script[@]}" bash -c 'trap "echo heard > \"$1\"; exit 9" TERM; echo > "$1.up"; for _ in {1..100}; do sleep 0.1; done' sh "$work/term" 2>/dev/null &
run=$!
until [[ -e $work/term.up ]]; do sleep 0.05; done
kill -TERM "$run"
wait "$run"
code=$?
check "TERM reaches the tests" test -e "$work/term"
check "...it waits for how they end" test "$code" -eq 9
check "...and ends the nodes" gone "$built"

# Ctrl-C in a terminal goes to all of them. nextest hears it too, ends its tests, and takes a second one for "at once".
start "$work/target/debug/bark" node --background; built=$node
python3 -I - "$work/int" "${script[@]}" <<'PY'
import os, pty, sys, time
says = sys.argv[1]
tests = 'n=0; trap "n=\\$((n + 1))" INT; echo > "$1.up"; for _ in 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15; do sleep 0.1; done; echo $n > "$1"; exit 5'
pid, terminal = pty.fork()
if pid == 0:
    os.execvp(sys.argv[2], sys.argv[2:] + ["bash", "-c", tests, "sh", says])
while not os.path.exists(says + ".up"):
    time.sleep(0.05)
time.sleep(0.2)
os.write(terminal, b"\x03")
try:
    while os.read(terminal, 4096):
        pass
except OSError:
    pass
sys.exit(os.waitstatus_to_exitcode(os.waitpid(pid, 0)[1]))
PY
code=$?
check "Ctrl-C reaches the tests once" test "$(cat "$work/int" 2>/dev/null)" = 1
check "...it waits for how they end" test "$code" -eq 5
check "...and ends the nodes" gone "$built"

if [ "$fails" -gt 0 ]; then
  echo "$fails check(s) failed"
  exit 1
fi
echo "end-nodes-test: all checks passed"
