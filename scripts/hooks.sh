#!/bin/sh
# Puts the push hook into git's own folder of this clone, with the search for secrets that it starts:
#   scripts/hooks.sh        (or `make hooks`)
#
# Copied, because a hook that git takes from the working copy is the one of the branch that is checked out: a
# checkout of somebody's branch would run what that branch brings.
set -eu
unset CDPATH
cd "$(dirname "$0")/.."

refuse() {
    echo "hooks: $*, so nothing changed" >&2
    exit 1
}
hooks="$(git rev-parse --git-common-dir)/hooks"
hook="$hooks/pre-push"
if [ -e "$hook" ] && ! grep -qF 'Installed by `make hooks`' "$hook"; then
    refuse "$hook is not bark's"
fi
# An earlier `make hooks` had set this one.
ours=$(printf 'local\t.githooks')
others=$(git config --show-scope --get-all core.hooksPath | grep -vxF "$ours") || :
[ -z "$others" ] || refuse "git takes its hooks from another place, by core.hooksPath ($others)"

# Each file is put in place whole, and the old setting goes last. Wherever this stops, a push is checked or refused.
put() {
    cp "$1" "$2.new"
    chmod +x "$2.new"
    mv "$2.new" "$2"
}
mkdir -p "$hooks"
put scripts/secrets.sh "$hooks/bark-secrets.sh"
put .githooks/pre-push "$hook"
if git config --local core.hooksPath >/dev/null; then git config --local --unset-all core.hooksPath; fi
echo "pre-push hook installed: every push looks for secrets and runs 'make gates'"
