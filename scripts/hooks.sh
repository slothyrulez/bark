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

# An earlier `make hooks` had set this. Where it is not the only one, it comes back: without it, git would look in
# the other place, and a push would go out with no check.
old=
back() { [ -z "$old" ] || git config --local core.hooksPath "$old"; }
trap back EXIT
if [ "$(git config --local core.hooksPath)" = .githooks ]; then
    old=.githooks
    git config --local --unset-all core.hooksPath
fi
if other=$(git config core.hooksPath); then
    refuse "git takes its hooks from $other (core.hooksPath)"
fi

mkdir -p "$hooks"
cp scripts/secrets.sh "$hooks/bark-secrets.sh"
cp .githooks/pre-push "$hook"
chmod +x "$hooks/bark-secrets.sh" "$hook"
old=
echo "pre-push hook installed: every push looks for secrets and runs 'make gates'"
