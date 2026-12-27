#!/bin/sh
# Installs what package.sh put into dist/ as somebody with a new computer would, and looks whether all of it is there: each
# program, of this version and this commit.
#   scripts/try-package.sh FOLDER     an empty one, which is the home folder for it
# On Linux it also starts the node, and leaves it running: this is made for a computer that is thrown away afterwards.
set -eu
unset CDPATH
[ $# -eq 1 ] && [ -d "$1" ] || { echo "usage: scripts/try-package.sh FOLDER" >&2; exit 1; }
home=$(cd "$1" && pwd)
cd "$(dirname "$0")/.."

fail() {
    echo "try-package.sh: $*" >&2
    exit 1
}
# With nothing of who runs this. Only its owner may open the folder of the node, or bark does not take it.
mkdir -m 700 "$home/run"
new() { env -i HOME="$home" XDG_RUNTIME_DIR="$home/run" PATH=/usr/bin:/bin:/usr/sbin:/sbin "$@"; }

new sh dist/install.sh
bin=$home/.local/bin
expected=$({ echo bark; ls extensions; } | LC_ALL=C sort)
found=$(cd "$bin" && find . -type f | sed 's|^\./||' | LC_ALL=C sort)
[ "$found" = "$expected" ] || fail "it should have installed
$expected
and not
$found"
version=$(sed -n '/^\[workspace\.package\]/,/^$/s/^version = "\(.*\)"$/\1/p' Cargo.toml)
commit=$(git describe --always --abbrev=7 --exclude '*')
for program in $expected; do
    said=$(new "$bin/$program" --version)
    # An extension says more in a second line.
    said=$(echo "$said" | head -1)
    echo "$said"
    [ "$said" = "$program $version ($commit)" ] || fail "it should be $program $version ($commit)"
done
# Whether bark finds each extension. For all at once it fails where there is no agent program. Without a pipe, which would
# hide such a failure.
for extension in extensions/bark-*; do
    new "$bin/bark" setup "${extension#extensions/bark-}"
done
if [ "$(uname -s)" = Linux ]; then
    new "$bin/bark" restart
    new "$bin/bark" status
fi
