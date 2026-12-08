#!/bin/sh
# Chapter 21: a release of platodb, made on this machine and published
# nowhere. Everything lands in dist/ here.
#
# 1. A release build in its own target folder (target/dist), with the
#    build's folders mapped to fixed names (--remap-path-prefix) and, on
#    macOS, the shared library's install name fixed, so the binaries do
#    not depend on where the source or Cargo's cache sit: repro.sh builds
#    again elsewhere and compares the bytes.
# 2. The archive dist/platodb-VERSION-TARGET.tar.gz: bin/platodb, lib/
#    (the static and the shared C library), include/platodb.h,
#    python/platodb.py, README.txt; files in a fixed order with fixed
#    owners and times, so the same binaries give the same archive.
# 3. dist/SHA256SUMS: the SHA-256 of each artifact.
# 4. dist/platodb.rb: a Homebrew formula for the archive (its URL is the
#    local file; a published one would name a download address).
# 5. The browser build as an npm package (npm pack: dist/platodb-web-
#    VERSION.tgz), if npm is installed. Its license is UNLICENSED, npm's
#    word for "no license granted", until the author picks one.
# 6. The archive unpacked in dist/try/ and its parts used: the binary,
#    the shared library from Python, the static one from C. And
#    `cargo install` from the source into dist/cargo/.
set -e
HERE=$(cd "$(dirname "$0")" && pwd)
cd "$HERE/../platodb"
C="$PWD"
CARGO_HOME=${CARGO_HOME:-$HOME/.cargo}
VERSION=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
TARGET=$(rustc -vV | sed -n 's/^host: //p')
NAME="platodb-$VERSION-$TARGET"
DIST="$HERE/dist"
rm -rf "$DIST"
mkdir -p "$DIST/$NAME/bin" "$DIST/$NAME/lib" "$DIST/$NAME/include" \
  "$DIST/$NAME/python"

RUSTFLAGS="--remap-path-prefix=$C=/platodb"
RUSTFLAGS="$RUSTFLAGS --remap-path-prefix=$CARGO_HOME=/cargo"
export RUSTFLAGS
export CARGO_TARGET_DIR="$C/target/dist"
# On macOS a shared library carries its own path, the install name,
# which programs linked with it record; by default it is the absolute path
# the linker wrote it to. A released library names itself @rpath/...: the
# program's run-time search path decides.
case $(uname -s) in
  Darwin) SHARED=libplatodb.dylib; SYSLIBS="-liconv"
    LINK="-C link-arg=-Wl,-install_name,@rpath/$SHARED" ;;
  *) SHARED=libplatodb.so; SYSLIBS="-lgcc_s -lutil -lrt -lpthread -lm -ldl"
    LINK="" ;;
esac
cargo build -q --locked --release -p platodb-cli
cargo rustc -q --locked --release -p platodb --features capi --lib \
  --crate-type cdylib,staticlib -- $LINK
R="$CARGO_TARGET_DIR/release"
cp "$R/platodb" "$DIST/$NAME/bin/"
cp "$R/libplatodb.a" "$R/$SHARED" "$DIST/$NAME/lib/"
cp platodb/include/platodb.h "$DIST/$NAME/include/"
cp "$HERE/python/platodb.py" "$DIST/$NAME/python/"
cat > "$DIST/$NAME/README.txt" <<EOF
platodb $VERSION for $TARGET

bin/platodb          the command line and shell: platodb shell FILE
lib/libplatodb.a     the C library, static: cc ... lib/libplatodb.a $SYSLIBS
lib/$SHARED  the C library, shared
include/platodb.h    its header
python/platodb.py    the Python binding (loads ../lib/$SHARED)
EOF
cd "$DIST"
# A tar archive records names, owners, modes and times: fixed here, and
# the names sorted, so only the files' bytes decide the archive's bytes.
touch -t 202612070000 "$NAME" "$NAME"/* "$NAME"/*/*
if tar --version 2>/dev/null | grep -q GNU; then
  tar --sort=name --owner=0 --group=0 --numeric-owner --format=ustar \
    -cf "$NAME.tar" "$NAME"
else
  # bsdtar (macOS): no AppleDouble files for extended attributes.
  find "$NAME" | LC_ALL=C sort > files.txt
  COPYFILE_DISABLE=1 tar --no-xattrs --no-mac-metadata --format ustar \
    --uid 0 --gid 0 --uname root --gname root -n -cf "$NAME.tar" -T files.txt
  rm files.txt
fi
gzip -n -9 "$NAME.tar"
rm -rf "$NAME"

if command -v sha256sum >/dev/null; then S=sha256sum; else S="shasum -a 256"; fi
SUM=$($S "$NAME.tar.gz" | cut -d' ' -f1)
cat > platodb.rb <<EOF
# A Homebrew formula for platodb $VERSION ($TARGET), written by package.sh.
class Platodb < Formula
  desc "Database virtual machine: SQL, documents and graphs in one file"
  homepage "https://github.com/OWNER/platodb"
  url "file://$DIST/$NAME.tar.gz"
  sha256 "$SUM"
  version "$VERSION"

  def install
    bin.install "bin/platodb"
    lib.install Dir["lib/*"]
    include.install "include/platodb.h"
  end

  test do
    assert_match "platodb $VERSION", shell_output("#{bin}/platodb --version")
  end
end
EOF

if command -v npm >/dev/null; then
  cd "$C"
  unset RUSTFLAGS
  cargo build -q --locked --target wasm32-unknown-unknown --profile web \
    -p platodb-web
  N="$DIST/npm"
  mkdir -p "$N/pkg"
  cp "$CARGO_TARGET_DIR/wasm32-unknown-unknown/web/platodb_web.wasm" \
    "$N/pkg/platodb.wasm"
  W="$HERE/../ch20-browser/web"
  cp "$W/platodb.js" "$W/worker.js" "$W/idb.js" "$N/"
  cat > "$N/package.json" <<EOF
{
  "name": "platodb-web",
  "version": "$VERSION",
  "description": "platodb in a browser: a dedicated worker, OPFS, one file",
  "type": "module",
  "main": "platodb.js",
  "files": ["platodb.js", "worker.js", "idb.js", "pkg/platodb.wasm"],
  "license": "UNLICENSED"
}
EOF
  cd "$DIST"
  npm pack --silent ./npm > /dev/null
  rm -rf npm
fi

$S *.tar.gz *.tgz 2>/dev/null > SHA256SUMS || true
echo "== dist/"
ls -l | awk 'NR > 1 {print $5, $NF}'
cat SHA256SUMS
$S -c SHA256SUMS

echo "== the archive, unpacked and used"
mkdir try
tar -xzf "$NAME.tar.gz" -C try
P="$DIST/try/$NAME"
"$P/bin/platodb" --version
"$P/bin/platodb" sql try/t.db \
  "CREATE TABLE t (id int, s text, PRIMARY KEY (id));" \
  "INSERT INTO t VALUES (1, 'from the archive');"
cc -O2 -I "$P/include" "$HERE/c/query.c" "$P/lib/libplatodb.a" $SYSLIBS \
  -o try/query
echo "SELECT * FROM t;" | try/query try/t.db
# PLATODB_LIB empty: the binding finds the library next to it, in ../lib.
PLATODB_LIB= ${PYTHON:-python3} -c 'import sys
sys.path.insert(0, sys.argv[1])
import platodb
print(platodb.version, platodb._library_path())' "$P/python" |
  sed "s|$DIST/||"

echo "== cargo install, from the source"
cd "$C"
unset RUSTFLAGS CARGO_TARGET_DIR
cargo install -q --locked --path platodb-cli --root "$DIST/cargo" \
  --target-dir "$C/target"
"$DIST/cargo/bin/platodb" --version
