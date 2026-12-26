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
# The shell drops a line break at the end of a name that a program prints. And a dash at the start is an
# option for `mkdir`, and alone the folder from before for `cd`.
case $to in
*"
"*) fail "--to names a folder with a line break. Nothing was installed" ;;
-*) to=./$to ;;
esac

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
# One name for the folder, the one without links, for what is looked at, written to and said: behind a link,
# `..` is one folder for `cd` and another one for every other program. The folder is made first, because a
# name such as `bin/new/..` is a folder that is there already, with what lies in it.
physical() {
    (cd -P -- "$1" 2>/dev/null && pwd)
}
mkdir -p "$to" || fail "cannot make $to. Nothing was installed"
folder=$(physical "$to") || fail "cannot open $to. Nothing was installed"
to=$folder
# bark may be a link to the real one. That one has to be the new one: `bark setup` writes it into the settings
# of the agents, and bark looks for the others next to it. So they all go into its folder, and the link stays.
link=
if [ -L "$to/bark" ] && ! [ -d "$to/bark" ]; then
    link=$to/bark
    advice="Nothing was installed. Remove the link, or name another folder with --to"
    # What the computer cannot open through the link would not run afterwards, wherever the new one went.
    [ -f "$link" ] ||
        fail "$link is a link that leads to no file: to nothing, in a circle, or to what cannot be opened. $advice"
    real=$link
    hops=0
    while [ -L "$real" ] && [ "$hops" -lt 20 ]; do
        hops=$((hops + 1))
        leads=$(readlink "$real") || break
        case $leads in
        /*) ;;
        *) leads=${real%/*}/$leads ;;
        esac
        folder=$(physical "$(dirname "$leads")") || break
        real=${folder%/}/$(basename "$leads")
    done
    # It did not get to the file that the computer opens: there is no `readlink`, there are more links than
    # it follows, or a name in one of them ends in a line break.
    [ ! -L "$real" ] && [ "$real" -ef "$link" ] || fail "cannot find the file that $link leads to. $advice"
    # The new one would lie next to it, and the link would go on to the old one.
    [ "${real##*/}" = bark ] || fail "$link is a link to $real, which is not named bark. $advice"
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
    echo "Next: \`bark setup\` shows what it adds to your agent programs, \`bark setup --write\` adds it."
fi
# Nothing was written beside the link. What lies there under one of these names is not the new one.
if [ -n "$link" ]; then
    for program in $programs; do
        beside=${link%/*}/$program
        [ -e "$beside" ] || continue
        [ "$beside" -ef "$to/$program" ] ||
            echo "$beside was left as it is. On a Mac, bark may start it and not the new $program: remove it."
    done
fi
runs=$(command -v bark || true)
if [ "$runs" -ef "$to/bark" ]; then
    exit 0
fi
# By whatever spelling.
in_path() {
    rest=$PATH
    while [ -n "$rest" ]; do
        [ "${rest%%:*}" -ef "$1" ] && return 0
        case $rest in
        *:*) rest=${rest#*:} ;;
        *) rest= ;;
        esac
    done
    return 1
}
# The folder of a link will do as well.
in_path "$to" || in_path "${link%/*}" ||
    echo "$to is not in your PATH. Add it, or write $to/bark in place of bark."
case $runs in
/*) echo "\`bark\` still runs $runs, which comes first in your PATH." ;;
esac
