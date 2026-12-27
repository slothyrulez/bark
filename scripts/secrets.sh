#!/bin/sh
# Looks for secrets in what a push would send: the new commits with their messages and authors, the
# text of a tag, and the name of the branch. The push hook runs it.
#   scripts/secrets.sh <object> <where it goes> <name of the branch or tag there>
#
# Words that are private to you go in a file outside the repository, one in each line:
#   git config bark.privateWords ~/.config/words-to-keep-private
set -eu
object=$1 to=$2 name=$3

refuse() {
    echo "secrets: $*" >&2
    exit 1
}
command -v gitleaks >/dev/null || refuse "gitleaks is missing, see 'make doctor'"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

# What gitleaks does not read in the commits: all but the files, and what only a merge changed.
echo "$name" > "$work/around"
while [ "$(git cat-file -t "$object")" = tag ]; do
    git cat-file tag "$object" > "$work/tag"
    cat "$work/tag" >> "$work/around"
    object=$(sed -n '1s/^object //p' "$work/tag")
done
[ "$(git cat-file -t "$object")" = commit ] || refuse "$name leads to no commit, so nothing can look into it"

# Asked there, because what this clone remembers of a remote may be about another place.
git ls-remote --heads --tags "$to" > "$work/there"
known=
while read -r sha _; do
    if commit=$(git rev-parse --quiet --verify "$sha^{commit}"); then known="$known ^$commit"; fi
done < "$work/there"

new() {
    # shellcheck disable=SC2086
    git -c core.quotePath=false log --no-color --no-ext-diff --no-textconv "$@" "$object" $known
}
# Not a bare hash: after some words gitleaks takes one for a key.
new --format='commit %H%n%an <%ae>%n%cn <%ce>%n%B' >> "$work/around"
new --format='commit %H' --merges --cc --text --unified=0 >> "$work/around"

leaks() {
    gitleaks "$@" --no-banner --no-color --redact --verbose --log-level error >&2 ||
        refuse "there is a secret in what you push. Take it out of the commits, and replace it: it may be known"
}
leaks git --log-opts="$object$known"
leaks stdin < "$work/around"

words=$(git config --type=path bark.privateWords) || exit 0
[ -r "$words" ] || refuse "cannot read $words, which bark.privateWords names"
# Only a letter before or after it makes it a part of another word.
sed 's/^[[:space:]]*//;s/[[:space:]]*$//;/^#/d;/^$/d;s/[][\\.*^$(){}?+|]/\\&/g;s/.*/(^|[^[:alpha:]])&([^[:alpha:]]|$)/' "$words" > "$work/words"
# Without the lines that a commit takes out: they were found when they came, or are there already.
new --format=%H --patch --text --unified=0 > "$work/patches"
sed '/^-/d' "$work/around" "$work/patches" > "$work/all"
# Once more without zeros, for UTF-16.
tr -d '\000' < "$work/all" > "$work/narrow"
found=0
grep --no-filename --text --extended-regexp --ignore-case --file="$work/words" "$work/all" "$work/narrow" >&2 || found=$?
case $found in
    0) refuse "there is a private word in what you push, see above" ;;
    1) ;;
    *) refuse "cannot look for private words: grep failed" ;;
esac
