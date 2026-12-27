#!/usr/bin/env bash
# Runs a command that tests bark, and afterwards ends the nodes that it left behind: a node outlives whoever started it, and a
# test that is cut off (at its time limit, after the first failure, by Ctrl-C) does not end its own.
#   scripts/end-nodes.sh cargo nextest run --workspace
# It ends only what runs as `bark node --background` from the build folder of this checkout, so also the nodes of another run
# that tests the same build folder at the same time. It ends with the exit code of the command.
set -uo pipefail
cd "$(dirname "$0")/.." || exit 1

left() { # the process id of each such node
  local folder real pid line program
  folder=$(cargo metadata --format-version 1 --no-deps 2>/dev/null | sed -n 's/.*"target_directory":"\([^"]*\)".*/\1/p')
  # Without a folder that begins at the root, none is one of ours.
  [[ $folder == /?* ]] && real=$(cd "$folder" 2>/dev/null && pwd -P) && [[ $real == /?* ]] || return 0
  ps axww -o pid=,command= | while read -r pid line; do
    [[ "$line " == *"bark node --background "* ]] || continue
    # The program itself: anybody can write a command line. A Mac has no /proc, and shows the path as it was started.
    if [[ -d /proc/self ]]; then program=$(readlink "/proc/$pid/exe"); else program=$(ps -ww -o comm= -p "$pid"); fi
    # So Linux shows one that was built anew since.
    program=${program% (deleted)}
    case $program in "$folder"/*/bark | "$real"/*/bark) echo "$pid" ;; esac
  done
}

# With &, because a shell that waits for a command in the foreground hears of TERM only when that is over. But then the
# command ignores Ctrl-C and has nothing to read. The tests need both as they were, and the bash of a Mac cannot undo the first.
perl -e '$SIG{INT} = $SIG{QUIT} = "DEFAULT"; exec { $ARGV[0] } @ARGV or exit 127' -- "$@" <&0 &
run=$!
# Ctrl-C reaches the command by itself, and it still has to end its tests.
trap : INT
trap 'kill -TERM "$run" 2>/dev/null' TERM HUP
code=0
wait "$run" || code=$?
while kill -0 "$run" 2>/dev/null; do
  code=0
  wait "$run" || code=$?
done
trap '' INT TERM HUP
# KILL, because one that was stopped by a signal does not hear TERM.
for pid in $(left); do
  kill -KILL "$pid" 2>/dev/null && echo "end-nodes: ended the node $pid, which the tests left behind" >&2
done
exit "$code"
