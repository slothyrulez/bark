#!/usr/bin/env bash
# Tests for secrets.sh, the push hook, `make hooks` and how package.sh stops, in small repositories of their own. The gates
# are a stub there. The keys are made up when it runs, so that none is in this file.
#   scripts/secrets-test.sh
set -uo pipefail

root="$(cd "$(dirname "$0")/.." && pwd)"
mkdir -p "$root/.scratch"
work=$(mktemp -d "$root/.scratch/secrets-test.XXXXXX")
fails=0
trap 'rm -rf "$work"' EXIT

# The one that `make hooks` needs. In the small repositories `make` is the stub.
real_make=$(command -v make)
mkdir "$work/bin"
# Cargo and other tools read settings in each folder above the one where they run, so the stub looks there too.
cat > "$work/bin/make" <<'STUB'
#!/bin/sh
if [ -n "${HOLD:-}" ]; then : > "$HOLD"; while [ -e "$HOLD" ]; do sleep 0.2; done; fi
echo "the gates run"
if [ -n "${LOUD:-}" ]; then seq 100000; echo "the last line"; : > "$SAID"; exit "$LOUD"; fi
echo "builds in ${CARGO_TARGET_DIR:-target}"
at=$PWD
while [ "$at" != / ]; do
    if grep -qs '^# theirs$' "$at/.cargo/config.toml"; then echo "with the settings of theirs"; fi
    at=$(dirname "$at")
done
STUB
chmod +x "$work/bin/make"
export PATH="$work/bin:$PATH" GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_SYSTEM=/dev/null
export XDG_CACHE_HOME="$work/cache"
export GIT_AUTHOR_NAME=test GIT_AUTHOR_EMAIL=test@localhost GIT_COMMITTER_NAME=test GIT_COMMITTER_EMAIL=test@localhost

a_key() { printf 'gh%s_%s' p "$(head -c 400 /dev/urandom | LC_ALL=C tr -dc A-Za-z0-9 | head -c 36)"; }

new() { # a repository that was pushed once, with the hook
  repo=$(mktemp -d "$work/repo.XXXXXX")
  git init -q --bare "$repo/remote"
  git init -q -b main "$repo/here"
  cd "$repo/here" || exit 1
  mkdir scripts .githooks
  cp "$root/scripts/secrets.sh" "$root/scripts/hooks.sh" scripts/
  cp "$root/.githooks/pre-push" .githooks/
  cp "$root/Makefile" .
  echo one > a.txt
  git add . && git commit -q -m base
  git remote add origin "$repo/remote"
  git push -q origin main 2>/dev/null
  "$real_make" -s hooks > "$repo/hooks.txt" 2>&1 || { echo "FAIL make hooks"; cat "$repo/hooks.txt"; exit 1; }
}
add() { echo "$2" >> "$1"; git add "$1"; git commit -q -m "${3:-a change}"; }
words() { printf '%s\n' "# private" "" "Zebra" "me@zebra.example" > "$repo/words"; git config bark.privateWords "$repo/words"; }

pushes() { # name, what is pushed
  local out
  if out=$(git push origin "${2:-main}" 2>&1 | tr -d "\0") && [[ $out == *"the gates run"* ]]; then echo "ok   $1"
  else echo "FAIL $1"; echo "$out" | sed 's/^/     /'; fails=$((fails + 1)); fi
}
refused() { # name, what it says, what is pushed
  local out
  if ! out=$(git push origin "${3:-main}" 2>&1 | tr -d "\0") && [[ $out == *"$2"* && $out != *"the gates run"* ]]; then echo "ok   $1"
  else echo "FAIL $1"; echo "$out" | sed 's/^/     /'; fails=$((fails + 1)); fi
}

new; add a.txt two
pushes "nothing private"

new; key=$(a_key); add a.txt "$key"
refused "a key in a file" "a secret"
out=$(git push origin main 2>&1)
if [[ $out == *"$key"* ]]; then echo "FAIL ...is not shown"; fails=$((fails + 1)); else echo "ok   ...is not shown"; fi

new; add a.txt "$(a_key)"; sed -i '$d' a.txt; git commit -qam "take it out"
refused "a key that a later commit takes out" "a secret"

new; add a.txt two "see $(a_key)"
refused "a key in a commit message" "a secret"

new; git tag -a v1 -m "see $(a_key)"
refused "a key in the text of a tag" "a secret" v1

new; git tag -a inner -m "see $(a_key)"; git tag -a outer -m outer inner 2>/dev/null; git tag -d inner >/dev/null
refused "a key in a tag that another tag names" "a secret" outer

new; git tag -a tree -m tree "main^{tree}"
refused "a tag of a folder, which no commit brings" "no commit" tree

new; git tag file main:a.txt
refused "a tag of a file" "no commit" file

new; add a.txt "$(a_key)"; git -c core.hooksPath=/dev/null push -q origin main 2>/dev/null
git init -q --bare "$repo/public"; git remote set-url origin "$repo/public"
refused "the remote leads to another place now" "a secret"

new; add a.txt "$(a_key)"; git -c core.hooksPath=/dev/null push -q origin main 2>/dev/null
git init -q --bare "$repo/public"; git config remote.origin.pushurl "$repo/public"
refused "a push goes to another place than a fetch" "a secret"

for word in zebra_laptop zebra2 my_zebra; do
  new; words; add a.txt "on $word"
  refused "a private word in $word" "a private word"
done

new; words; printf '# private\r\n  zebra \r\n' > "$repo/words"; add a.txt "a zebra"
refused "a list with other ends of lines and spaces around a word" "a private word"

new; words; echo "josé" >> "$repo/words"; add josé.txt two
refused "a private word with an accent in the name of a file" "a private word"

new; words; echo "a.b*c" >> "$repo/words"; add a.txt "a.b*c"
refused "a private word with signs" "a private word"

new; words; printf 'z\0e\0b\0r\0a\0' > w.txt; git add w.txt; git commit -q -m wide
refused "a private word in UTF-16" "a private word"

for grep in 'exit 2' 'exit 127'; do
  new; words; add a.txt two; mkdir "$repo/broken"; printf '#!/bin/sh\n%s\n' "$grep" > "$repo/broken/grep"; chmod +x "$repo/broken/grep"
  PATH="$repo/broken:$PATH" refused "grep fails with $grep" "cannot look"
done

new; words; add a.txt "the ZEBRA runs"
refused "a private word in a file" "a private word"

new; words; printf 'x\0zebra \n' > b.bin; git add b.bin; git commit -q -m binary
refused "a private word in a binary file" "a private word"

new; words; add a.txt two "from zebra"
refused "a private word in a commit message" "a private word"

new; words; mkdir zebra; add zebra/x two
refused "a private word in the name of a file" "a private word"

new; words; GIT_COMMITTER_EMAIL=me@zebra.example add a.txt two
refused "a private address of who commits" "a private word"

new; words; git switch -q -c zebra/new; add a.txt two
refused "a private word in the name of a branch" "a private word" zebra/new

new; words; git switch -q -c other; add a.txt left; git switch -q main; add a.txt right
git merge -q other >/dev/null 2>&1; echo zebra > a.txt; git add a.txt; git commit -q -m merge
refused "a private word that only a merge brings" "a private word"

merges() { # a merge that takes neither side, and the line that only it brings
  git switch -q -c "side$1" && add a.txt "left $1" && git switch -q main && add a.txt "right $1"
  git merge -q "side$1" >/dev/null 2>&1; echo "$2" > a.txt; git add a.txt; git commit -q -m "merge $1"
}
new; merges 1 "$(a_key)"
refused "a key that only a merge brings" "a secret"

# With a word like this one before it, the hash of the next commit looks like a key. Not every hash does.
new; for n in 1 2 3 4 5 6; do merges $n "\"$n wakes: api.\","; done
pushes "the hash of a merge is no key"
new; for n in 1 2 3 4 5 6; do add a.txt "$n" '"wakes: api.",'; done
pushes "the hash of a commit is no key"

new; words; add a.txt zebras
pushes "a part of another word is none"

new; add a.txt zebra; git -c core.hooksPath=/dev/null push -q origin main 2>/dev/null
words; sed -i '$d' a.txt; git commit -qam "take it out"
pushes "what was pushed before may be taken out"

new; add a.txt zebra; git init -q --bare "$repo/public"; words
git -c core.hooksPath=/dev/null push -q origin main 2>/dev/null; git remote add public "$repo/public"
if out=$(git push public main 2>&1); then echo "FAIL what another remote has is new to this one"; fails=$((fails + 1))
else echo "ok   what another remote has is new to this one"; fi

new; git config bark.privateWords "$repo/gone"; add a.txt two
refused "the list of words is gone" "cannot read"

new; add a.txt two; mkdir "$repo/few"; for t in git sh bash env sed grep cat mktemp rm tr dirname mkdir mv tee cmp cksum cut; do ln -s "$(command -v $t)" "$repo/few/$t"; done
ln -s "$work/bin/make" "$repo/few/make"
PATH="$repo/few" refused "gitleaks is not installed" "gitleaks"

says() { # name, what is true
  if "${@:2}"; then echo "ok   $1"; else echo "FAIL $1"; fails=$((fails + 1)); fi
}
ran() { [ -e "$repo/ran" ]; }
not() { ! "$@"; }
theirs() { # a branch of somebody else, with programs where hooks are looked for
  git switch -q -c theirs
  for file in .githooks/post-checkout .githooks/pre-push scripts/secrets.sh; do
    printf '#!/bin/sh\ntouch "%s"\n' "$repo/ran" > "$file"; chmod +x "$file"
  done
  mkdir .cargo target; echo "# theirs" > .cargo/config.toml
  echo mine > "$repo/mine.txt"; ln -s "$repo/mine.txt" target/pre-push-failed.log.new
  git add . && git add -f target && git commit -q -m theirs && git switch -q main; rm -f "$repo/ran"
}

new; theirs; git switch -q theirs
says "a branch that is looked at runs nothing" not ran
git branch -q mine main; git switch -q mine; add a.txt two; git switch -q theirs
pushes "another branch is pushed from there" mine
says "...with nothing of theirs" not ran
git branch -q again main; out=$(git push origin again 2>&1)
says "...nor their settings" test "${out#*of theirs}" = "$out"
says "...nor what they built" test "${out#*builds in "$PWD/.git/"}" != "$out"
says "...nor through their links" test "$(cat "$repo/mine.txt")" = mine

new; git config core.hooksPath .githooks; "$real_make" -s hooks >/dev/null 2>&1; theirs; git switch -q theirs
says "make hooks takes the old setting away" not ran

for file in .githooks/pre-push scripts/secrets.sh; do
  new; echo "# more" >> $file; git commit -qam "a new one"
  out=$(git push origin main 2>&1)
  says "a hook that is older than $file says so" test "${out#*make hooks}" != "$out"
done
"$real_make" -s hooks >/dev/null 2>&1; add a.txt two; out=$(git push origin main 2>&1)
says "...and not after make hooks" test "${out#*make hooks}" = "$out"

new; echo "echo mine" > .git/hooks/pre-push
says "a hook of somebody else stays" not "$real_make" -s hooks 2>/dev/null
says "...as it is" test "$(cat .git/hooks/pre-push)" = "echo mine"
git config core.hooksPath .githooks; "$real_make" -s hooks >/dev/null 2>&1
says "...and git still finds the hook that it had" test "$(git config core.hooksPath)" = .githooks

new; mkdir "$repo/all"; printf '[core]\n\thooksPath = %s\n' "$repo/all" > "$repo/global"
GIT_CONFIG_GLOBAL="$repo/global" says "a folder for the hooks of all repositories gets none" not "$real_make" -s hooks 2>/dev/null
says "...and is as it was" test -z "$(ls "$repo/all")"
git config core.hooksPath .githooks; GIT_CONFIG_GLOBAL="$repo/global" "$real_make" -s hooks >/dev/null 2>&1; add a.txt "$(a_key)"
GIT_CONFIG_GLOBAL="$repo/global" refused "...and nothing goes out unchecked" "make hooks"

new; git worktree add -q "$repo/second" -b second 2>/dev/null; cd "$repo/second" || exit 1; add a.txt "$(a_key)"
refused "a second working copy has the hook too" "a secret" second

new; git worktree add -q "$repo/second" -b second 2>/dev/null; mv .git/hooks/pre-push "$repo/away"; cd "$repo/second" || exit 1
"$real_make" -s hooks >/dev/null 2>&1; add a.txt "$(a_key)"
refused "make hooks in a second working copy puts it where git looks" "a secret" second

new; mkdir "$repo/full"; printf '#!/bin/sh\nfor to; do :; done; : > "$to"; exit 1\n' > "$repo/full/cp"; chmod +x "$repo/full/cp"
PATH="$repo/full:$PATH" "$real_make" -s hooks >/dev/null 2>&1; add a.txt "$(a_key)"
refused "make hooks stops half way, and the old hook still looks" "a secret"

new; git branch -q other; add a.txt two
out=$(env -u HOME -u XDG_CACHE_HOME git push origin main 2>&1)
says "what is checked out needs no other folder" test "${out#*the gates run}" != "$out"
out=$(env -u HOME -u XDG_CACHE_HOME git push origin other 2>&1)
says "...and another branch is not pushed without one" test "${out#*the gates run}" = "$out"
out=$(HOME="$repo/home" XDG_CACHE_HOME=near git push origin other 2>&1)
says "a folder that is not a full path is not taken" test -d "$repo/home/.cache/bark-gates" -a ! -e near

new; git branch -q other; git branch -q third; git push -q origin other >/dev/null 2>&1; cp -r "$repo/here" "$repo/copy"; mv "$repo/here" "$repo/moved"
cd "$repo/copy" || exit 1
pushes "a copy of a clone that is gone checks another branch" third
cd "$repo/moved" || exit 1; git branch -q fourth
pushes "...and so does one that was moved" fourth

new; git branch -q other; git branch -q third; add a.txt two
HOLD="$repo/runs" git push -q origin other >/dev/null 2>&1 & first=$!
until [ -e "$repo/runs" ] || ! kill -0 "$first" 2>/dev/null; do sleep 0.2; done
refused "a second push from here, while the first is checked" "another push" third
mv "$repo/runs" "$repo/ran"; wait "$first"; says "...and the first goes out" test $? = 0
pushes "...and the second one after it" third

new; git branch -q other; add a.txt two
XDG_CACHE_HOME="$PWD/near" git push origin other > "$repo/said" 2>&1
says "a folder within this checkout is not taken" grep -q "within this checkout" "$repo/said"

new; git branch -q other; add a.txt two; mkdir near; echo "$PWD/near" > .git/bark-gates; echo "not committed" > a.txt
pushes "a folder that is no working copy of its own is not used for the gates" other
says "...and what was not committed is still there" test "$(cat a.txt)" = "not committed"

new; cp "$root/scripts/package.sh" scripts/; git add .; git commit -q -m package
out=$(TMPDIR="$repo/nowhere" sh scripts/package.sh x86_64-unknown-linux-musl 2>&1); code=$?
says "package.sh stops where there is no temporary folder" test "$code" != 0 -a -d "$repo/here/.git" -a -e "$repo/here/a.txt"

new; add a.txt two; out=$(CDPATH=.:/tmp git push origin main 2>&1)
says "folders that cd looks in do not disturb the hook" test "${out#*make hooks}" = "$out"

# As when git push talks to ssh: a pipe that does not wait, and somebody who reads it late. Whoever writes there while it is
# full gets an error.
late() { # how the gates end, what is pushed
  rm -f "$repo/loud"
  SAID="$repo/loud" LOUD=$1 python3 -I - "$2" <<'PY'
import fcntl, os, subprocess, sys, time
r, w = os.pipe()
fcntl.fcntl(w, fcntl.F_SETFL, fcntl.fcntl(w, fcntl.F_GETFL) | os.O_NONBLOCK)
push = subprocess.Popen(["git", "push", "-q", "origin", sys.argv[1]], stdin=subprocess.DEVNULL, stdout=w, stderr=w)
os.close(w)
for _ in range(300):
    if os.path.exists(os.environ["SAID"]):
        break
    time.sleep(0.1)
got = 0
while more := os.read(r, 65536):
    got += len(more)
assert got < 500000, "nothing was lost on the way, so this shows nothing"
sys.exit(push.wait())
PY
}
log=.git/pre-push-failed.log
full() { # a push whose pipe is full from the start, before the hook says anything
  python3 -I - "$1" <<'PY'
import fcntl, os, subprocess, sys
r, w = os.pipe()
fcntl.fcntl(w, fcntl.F_SETFL, fcntl.fcntl(w, fcntl.F_GETFL) | os.O_NONBLOCK)
try:
    while True:
        os.write(w, b"x" * 4096)
except BlockingIOError:
    pass
push = subprocess.Popen(["git", "push", "-q", "origin", sys.argv[1]], stdin=subprocess.DEVNULL, stdout=w, stderr=w)
sys.exit(push.wait(60))
PY
}
new; echo "# more" >> .githooks/pre-push; git commit -qam "a new one"
says "a note that nobody can read stops nothing" full main
new; git branch -q other; add a.txt two; echo "not committed" >> a.txt
says "...and neither does the one about another branch" full other
new; git branch -q other; add a.txt two
says "gates that failed stop the push, also when what they say gets lost" not late 1 main
says "...and the log has all of it" grep -q "the last line" "$log"
says "gates that passed let it out, also then" late 0 main
says "...and leave no log that looks like theirs" not test -e "$log" -o -e "$log.new" -o -e "$log.ok"
says "...but that of the failure is still there" grep -q "the last line" "$log.before"
add a.txt three; echo "not committed" >> a.txt
says "...and so it is for another branch" late 0 other

new; add a.txt two; : > "$log.ok"
says "what an older run left does not let out what failed" not late 1 main

new; add a.txt two; echo old > "$log"
HOLD="$repo/runs" git push -q origin main >/dev/null 2>&1 & first=$!
until [ -e "$repo/runs" ] || ! kill -0 "$first" 2>/dev/null; do sleep 0.2; done
says "the log of an older run is moved away before the gates run" test ! -e "$log" -a "$(cat "$log.before")" = old
rm -f "$repo/runs"; wait "$first"

[ "$fails" -eq 0 ] || { echo "$fails failed"; exit 1; }
