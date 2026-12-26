#!/bin/sh
# Builds the ready-made bark for the given targets and packs each one into dist/:
#   scripts/package.sh x86_64-unknown-linux-musl aarch64-unknown-linux-musl
# Needs cargo-about and cargo-auditable, and cargo-zigbuild for Linux. Programs for macOS are built on a Mac.
set -eu
unset CDPATH
cd "$(dirname "$0")/.."
[ $# -gt 0 ] || { echo "usage: scripts/package.sh TARGET…" >&2; exit 1; }

# What is in the archive must be what the commit says.
[ -z "$(git status --porcelain)" ] || { echo "package.sh: commit your changes first" >&2; exit 1; }
BARK_COMMIT=$(git describe --always --abbrev=7 --exclude '*')
export BARK_COMMIT
# Error texts name source files. They must not name the folders of whoever builds this.
# The last one that fits counts.
RUSTFLAGS="--remap-path-prefix=$HOME=/home --remap-path-prefix=${CARGO_HOME:-$HOME/.cargo}=/cargo --remap-path-prefix=$PWD=/bark"
export RUSTFLAGS

mkdir -p dist
rm -f dist/bark-*.tar.gz dist/SHA256SUMS dist/install.sh
# Two steps: where mktemp fails, this has to stop, and not go on with the folder that it is in. A full path, because
# this script ends in another folder than it starts in.
work=$(mktemp -d)
work=$(cd "$work" && pwd)
trap 'rm -rf "$work"' EXIT
trap 'exit 1' HUP INT TERM
# And only that, so everything is compiled anew, in a folder of its own: 1.5 GB for each target. The caches of kache
# and zig are shared with other projects of whoever builds this, and do not check what they give back.
RUSTC_WRAPPER='' RUSTC_WORKSPACE_WRAPPER='' CARGO_TARGET_DIR=$work/target CARGO_BUILD_BUILD_DIR=$work/target
ZIG_GLOBAL_CACHE_DIR=$work/zig ZIG_LOCAL_CACHE_DIR=$work/zig CARGO_ZIGBUILD_CACHE_DIR=$work/zigbuild
export RUSTC_WRAPPER RUSTC_WORKSPACE_WRAPPER CARGO_TARGET_DIR CARGO_BUILD_BUILD_DIR
export ZIG_GLOBAL_CACHE_DIR ZIG_LOCAL_CACHE_DIR CARGO_ZIGBUILD_CACHE_DIR
cp LICENSE "$work/"
# cargo-about knows only packages. Rust's standard library is in every program, and musl in those for Linux.
cp "$(rustc --print sysroot)/share/doc/rust/COPYRIGHT-library.html" "$work/RUST-NOTICES.html"
# Each folder in extensions/ is a program, with the name of its folder.
programs=bark
for extension in extensions/*/; do
    [ -f "${extension}Cargo.toml" ] || { echo "package.sh: $extension has no Cargo.toml" >&2; exit 1; }
    name=$(basename "$extension")
    # grep reads lines: a name of two lines would pass with one of them, and the other would go to cargo.
    case $name in
    *"
"*)
        echo "package.sh: the name of a folder in extensions/ has a line break" >&2
        exit 1
        ;;
    esac
    # install.sh takes from the archive only what has such a name, and leaves out the rest without a word.
    if ! printf '%s\n' "$name" | LC_ALL=C grep -Eqx 'bark(-[a-z0-9]+)+'; then
        echo "package.sh: install.sh would not install a program with the name \"$name\": bark-, then a-z, 0-9 and -" >&2
        exit 1
    fi
    programs="$programs $name"
done
files="$programs LICENSE THIRD-PARTY-NOTICES RUST-NOTICES.html"

case "$*" in
*-linux-musl*)
    # Older ones answer in JSON.
    musl=$(zig env | sed -n 's/.*lib_dir"\{0,1\} *[:=] *"\([^"]*\)".*/\1/p' | head -1)/libc/musl/COPYRIGHT
    [ -f "$musl" ] || { echo "package.sh: cannot find the notice of musl that comes with zig" >&2; exit 1; }
    ;;
esac

for target in "$@"; do
    # shellcheck disable=SC2046 # One word for each program.
    case $target in
    *-linux-musl) cargo auditable zigbuild --release --locked $(printf ' -p %s' $programs) --target "$target" ;;
    *) cargo auditable build --release --locked $(printf ' -p %s' $programs) --target "$target" ;;
    esac
    # The extensions have no library that bark does not have.
    cargo about generate --locked --fail --target "$target" -m crates/bark/Cargo.toml about.hbs \
        -o "$work/THIRD-PARTY-NOTICES"
    case $target in
    *-linux-musl)
        printf '\n%s\nmusl, the C library\n\n' "$(printf '%080d' 0 | tr 0 =)" >>"$work/THIRD-PARTY-NOTICES"
        cat "$musl" >>"$work/THIRD-PARTY-NOTICES"
        ;;
    esac
    for program in $programs; do
        cp "$CARGO_TARGET_DIR/$target/release/$program" "$work/$program"
        if LC_ALL=C grep -aqF "$HOME/" "$work/$program"; then
            echo "package.sh: $program for $target names $HOME" >&2
            exit 1
        fi
        # `cargo audit bin` reads it, to find known holes in a bark that is installed somewhere.
        if ! LC_ALL=C grep -aqF .dep-v0 "$work/$program"; then
            echo "package.sh: $program for $target has no list of its libraries" >&2
            exit 1
        fi
    done
    # Root owns the files in it, not whoever builds this. GNU's tar and that of macOS say it differently.
    if tar --version | grep -q GNU; then
        tar --owner=root:0 --group=root:0 -czf "dist/bark-$target.tar.gz" -C "$work" $files
    else
        tar --uid 0 --gid 0 --uname root --gname root -czf "dist/bark-$target.tar.gz" -C "$work" $files
    fi
done

cp scripts/install.sh dist/
cd dist
set -- bark-*.tar.gz install.sh
if command -v sha256sum >/dev/null 2>&1; then sha256sum "$@"; else shasum -a 256 "$@"; fi >SHA256SUMS
cat SHA256SUMS
