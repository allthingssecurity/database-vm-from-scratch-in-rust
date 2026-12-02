#!/bin/sh
# Chapter 3: a new database file and its header; keys and rows byte by
# byte; a flipped bit caught by the header checksum; the key-order
# property tests with a million cases; the same file from the wasm build.
set -e
HERE=$(cd "$(dirname "$0")" && pwd)
cd "$HERE/../platodb"
cargo build -q --locked -p platodb-cli
P="$PWD/target/debug/platodb"
rm -rf "$HERE/work"
mkdir "$HERE/work"
cd "$HERE/work"
echo "== platodb init new.db"
"$P" init new.db
echo "== platodb inspect new.db"
"$P" inspect new.db
echo "== the first 64 bytes"
"$P" debug dump new.db 0 64
echo "== a key, part by part"
"$P" debug key 42 Pune desc:ts:0 NULL
"$P" debug decode 152a3050756e650001cd7fffffffffffffff01
echo "== values sorted by their key bytes"
"$P" debug sort 10 -3 2.5 NULL Pune nan -0.0 0.0 inf -inf "x'00'" true ts:5
echo "== a descending column of strings"
"$P" debug sort "desc:'a'" "desc:'a\x00'" "desc:'b'" "desc:''"
echo "== BINARY, then NOCASE (folded down, as SQLite does)"
"$P" debug sort B a _ Z
"$P" debug sort nocase:B nocase:a _ nocase:Z
echo "== a row"
"$P" debug row 42 Ada NULL 1.5 -0.0
echo "== CRC32C check value"
"$P" debug crc32c 123456789
echo "== one flipped bit in the header"
cp new.db bad.db
"$P" debug flip bad.db 28
"$P" inspect bad.db || echo "exit status $?"
echo "== property tests, a million cases each (release build)"
cd "$HERE/../platodb"
PLATODB_CASES=1000000 cargo test -q --release --locked -p platodb-format \
  --test keys -- --nocapture --test-threads 1
echo "== the same new.db from the wasm32-wasip2 build"
if command -v wasmtime >/dev/null 2>&1; then
  cargo build -q --locked -p platodb-cli --target wasm32-wasip2
  cd "$HERE/work"
  wasmtime run --dir . \
    "$HERE/../platodb/target/wasm32-wasip2/debug/platodb.wasm" init wasm.db
  cmp new.db wasm.db && echo "new.db and wasm.db are identical"
else
  echo "wasmtime is not installed: skipped (chapter 2, section 2.3)"
fi
