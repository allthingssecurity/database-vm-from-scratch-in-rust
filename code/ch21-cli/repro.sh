#!/bin/sh
# Chapter 21: is the release build reproducible? After run.sh and
# package.sh, this copies the workspace's source to another folder
# (WORK/elsewhere, with its own target folder and its own Cargo home,
# where Cargo downloads the dependencies again, as on another person's
# machine) and builds the release binary and the C library there twice:
# once as `cargo build` does by default, and once as package.sh does
# (--remap-path-prefix, and on macOS the library's install name). Each
# build is compared with its counterpart here: the default one with
# target/release (run.sh builds it), the other with target/dist
# (package.sh builds it).
set -e
HERE=$(cd "$(dirname "$0")" && pwd)
cd "$HERE/../platodb"
C="$PWD"
WORK=${WORK:-$HERE/work}
E="$WORK/elsewhere/platodb"
H="$WORK/elsewhere/cargo"
rm -rf "$WORK/elsewhere"
mkdir -p "$E"
# The source as git has it: every file but target/.
tar -cf - --exclude ./target . | (cd "$E" && tar -xf -)
case $(uname -s) in
  Darwin) SHARED=libplatodb.dylib
    LINK="-C link-arg=-Wl,-install_name,@rpath/$SHARED" ;;
  *) SHARED=libplatodb.so; LINK="" ;;
esac
if command -v sha256sum >/dev/null; then S=sha256sum; else S="shasum -a 256"; fi

# $1: extra flags for the C library's link (package.sh's install name).
build() {
  (cd "$E" && export CARGO_HOME="$H" &&
    cargo build -q --locked --release -p platodb-cli &&
    cargo rustc -q --locked --release -p platodb --features capi --lib \
      --crate-type cdylib,staticlib -- $1)
}
compare() {
  for f in platodb "$SHARED" libplatodb.a; do
    # The first 16 of the 64 hex digits of each SHA-256.
    a=$($S "$1/$f" | cut -c1-16)
    b=$($S "$2/$f" | cut -c1-16)
    if [ "$a" = "$b" ]; then
      echo "$f: same bytes ($a)"
    else
      echo "$f: different bytes ($a here, $b elsewhere)"
    fi
  done
}

echo "== built as cargo does by default, here and elsewhere"
CARGO_TARGET_DIR="$E/target" build
compare "$C/target/release" "$E/target/release"
echo "== built as package.sh builds a release"
RUSTFLAGS="--remap-path-prefix=$E=/platodb --remap-path-prefix=$H=/cargo" \
  CARGO_TARGET_DIR="$E/target/dist" build "$LINK"
compare "$C/target/dist/release" "$E/target/dist/release"
rm -rf "$WORK/elsewhere"
