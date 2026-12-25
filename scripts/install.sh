#!/bin/sh
# Installs bark for this user, or updates it: sh install.sh [--from FOLDER|https://…] [--to FOLDER]
# Without --from it takes the archive that lies next to this script. Without --to it goes where bark is
# already, or to ~/.local/bin. Where bark is a link, it goes where the link leads.
set -eu
# What the user set for a shell, for tar and for grep must not change what they do here.
unset CDPATH TAR_OPTIONS GREP_OPTIONS

fail() {
    echo "install.sh: $*" >&2
    exit 1
}

# Other programs have that name too.
version_of() {
    said=$("$1" --version 2>/dev/null </dev/null) || return 1
    case $said in
    "${1##*/} "[0-9]*) echo "$said" ;;
    *) return 1 ;;
    esac
}

from=$(dirname "$0")
to=
while [ $# -gt 0 ]; do
    case $1 in
    --from | --to)
        [ $# -ge 2 ] || fail "$1 needs a folder"
        [ "$1" = --from ] && from=$2 || to=$2
        shift 2
        ;;
    *) fail "unknown option $1. Usage: sh install.sh [--from FOLDER|https://…] [--to FOLDER]" ;;
    esac
done

case $(uname -m) in
x86_64 | amd64) cpu=x86_64 ;;
aarch64 | arm64) cpu=aarch64 ;;
*) cpu=$(uname -m) ;;
esac
case $(uname -s) in
Linux) target=$cpu-unknown-linux-musl ;;
Darwin) target=$cpu-apple-darwin ;;
*) fail "bark does not run on $(uname -s)" ;;
esac
archive=bark-$target.tar.gz

work=$(mktemp -d)
new=
half=
trap 'rm -rf "$work"; [ -z "$new" ] || rm -f "$new"-*; [ -z "$half" ] || echo "install.sh: $half" >&2' EXIT
trap 'exit 1' HUP INT TERM

for file in SHA256SUMS "$archive"; do
    case $from in
    https://*)
        curl --proto '=https' --tlsv1.2 -fsSL -o "$work/$file" "$from/$file" ||
            fail "cannot load $file from $from"
        ;;
    *://*) fail "it loads only from https:// or a folder" ;;
    *) cp "$from/$file" "$work/$file" 2>/dev/null || fail "there is no $file in $from" ;;
    esac
done

expected=$(awk -v name="$archive" '$2 == name || $2 == "*" name { print $1 }' "$work/SHA256SUMS")
if command -v sha256sum >/dev/null 2>&1; then
    found=$(sha256sum <"$work/$archive")
else
    found=$(shasum -a 256 <"$work/$archive")
fi
found=${found%% *}
[ -n "$expected" ] && [ "$expected" = "$found" ] ||
    fail "the checksum of $archive is not the one in SHA256SUMS. Nothing was installed"

# The archive says which programs it brings: bark, and one for each kind of agent. bark comes last,
# because it needs the others.
# In C, because in some languages a letter is not between a and z, and the order is another one.
programs=$(tar -tzf "$work/$archive" 2>/dev/null | LC_ALL=C grep -E '^bark(-[a-z0-9]+)*$' | LC_ALL=C sort -ru |
    tr '\n' ' ')
case $programs in
*" bark " | "bark ") ;;
*) fail "$archive has no bark in it. Nothing was installed" ;;
esac
# shellcheck disable=SC2086 # Each name is one word.
tar -xzf "$work/$archive" -C "$work" $programs || fail "cannot unpack $archive. Nothing was installed"
for program in $programs; do
    version=$(version_of "$work/$program") ||
        fail "this bark does not run on this computer. Nothing was installed"
done

before=$(command -v bark || true)
if [ -z "$to" ]; then
    case $before in
    /*) to=$(dirname "$before") ;;
    *) to=$HOME/.local/bin ;;
    esac
fi
# bark may be a link to the real one. That one has to be the new one: `bark setup` writes it into the settings
# of the agents, and bark looks for the others next to it. So they all go into its folder, and the link stays.
link=
if [ -L "$to/bark" ] && ! [ -d "$to/bark" ]; then
    asked=$(cd -- "$to" && pwd) || fail "cannot open $to. Nothing was installed"
    link=${asked%/}/bark
    refused="Nothing was installed. Remove the link, or use --to FOLDER"
    real=$link
    hops=0
    while [ -L "$real" ]; do
        hops=$((hops + 1))
        [ "$hops" -le 40 ] || fail "$link is a link that goes in a circle. $refused"
        leads=$(readlink "$real") || fail "cannot read the link $real. $refused"
        case $leads in
        /*) ;;
        *) leads=${real%/*}/$leads ;;
        esac
        # -P, because `..` in a link is the folder above the real one, not above a link that leads to it.
        real=$(cd -P -- "$(dirname "$leads")" 2>/dev/null && pwd -P) ||
            fail "$link is a link to $leads, which is not there. $refused"
        real=${real%/}/$(basename "$leads")
    done
    [ -e "$real" ] || fail "$link is a link to $leads, which is not there. $refused"
    # The new one would lie next to it, and the link would go on to the old one.
    [ "${real##*/}" = bark ] || fail "$link is a link to $real, which is not named bark. $refused"
    to=$(dirname "$real")
fi
for program in $programs; do
    old=
    if [ -d "$to/$program" ]; then
        fail "$to/$program is a folder. Nothing was installed"
    elif [ -e "$to/$program" ]; then
        old=$(version_of "$to/$program") ||
            fail "$to/$program is another program, or does not run. Nothing was installed. Remove it, or use --to FOLDER"
    fi
done

mkdir -p "$to" || fail "cannot make $to. Nothing was installed"
to=$(cd -- "$to" && pwd) || fail "cannot open $to. Nothing was installed"
# Each in one step, so there is always a whole one, and one that runs keeps its file.
new=$to/.bark-new-$$
for program in $programs; do
    cp "$work/$program" "$new-$program" || fail "cannot write to $to. Nothing was installed"
    chmod 755 "$new-$program"
done
for program in $programs; do
    if ! mv -f "$new-$program" "$to/$program"; then
        [ -n "$half" ] || echo "install.sh: cannot write to $to. Nothing was installed" >&2
        exit 1
    fi
    [ "$program" = bark ] || half="$to has the new $program, but not the new bark. Run this again"
done
half=
new=

if [ -n "$old" ]; then
    echo "Updated $to/bark from $old to $version."
    [ -z "$link" ] || echo "$link is a link to it."
    echo "The old one runs on until its node stops: \`bark status\` says so."
else
    echo "Installed $version as $to/bark."
    echo "Next: \`bark setup\` shows what it adds to Claude Code, \`bark setup --write\` adds it."
fi
runs=$(command -v bark || true)
if [ "$runs" -ef "$to/bark" ]; then
    exit 0
fi
# The folder of a link will do as well.
[ -n "$link" ] || asked=$to
case :$PATH: in
*":$to:"* | *":$asked:"*) ;;
*) echo "$to is not in your PATH. Add it, or write $to/bark in place of bark." ;;
esac
case $runs in
/*) echo "\`bark\` still runs $runs, which comes first in your PATH." ;;
esac
