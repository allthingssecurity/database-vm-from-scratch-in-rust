#!/bin/sh
# Chapter 4: the pager and the buffer pool. A traced look at reads,
# evictions and write-backs; a damaged page caught on its way in; LRU,
# CLOCK and 2Q on a skewed workload, with and without scans; and the
# memory a pool costs, natively and in WebAssembly. All counts, no times.
set -e
HERE=$(cd "$(dirname "$0")" && pwd)
cd "$HERE/../platodb"
cargo build -q --locked --release -p platodb-cli
P="$PWD/target/release/platodb"
rm -rf "$HERE/work"
mkdir "$HERE/work"
cd "$HERE/work"
"$P" init small.db >/dev/null
echo "== six new pages through a pool of two frames (PLATODB_TRACE=pager)"
PLATODB_TRACE=pager "$P" debug grow small.db 6 frames=2 2>&1
echo "== five lookups, two frames, LRU"
PLATODB_TRACE=pager "$P" debug cache small.db frames=2 lookups=5 \
  policy=lru 2>&1
echo "== one flipped bit in page 2"
"$P" debug flip small.db 8292
"$P" debug pages small.db || echo "exit status $?"
echo "== a file of 10,000 pages (40 MB)"
"$P" init big.db >/dev/null
"$P" debug grow big.db 10000
echo "== a skewed workload: 1,000,000 lookups, 500 frames (5% of the file)"
"$P" debug cache big.db
echo "== 100 frames (1%)"
"$P" debug cache big.db frames=100 lookups=200000
echo "== 2,000 frames (20%)"
"$P" debug cache big.db frames=2000 lookups=200000
echo "== the same, with a full scan every 2,000 lookups"
"$P" debug cache big.db frames=2000 lookups=200000 scans=100
echo "== the same, the scans reading each page once"
"$P" debug cache big.db frames=2000 lookups=200000 scans=100 once=yes
echo "== memory of a pool of 512 frames (the default)"
"$P" debug memory 512
echo "== the same in WebAssembly (wasm32-wasip2, wasmtime)"
if command -v wasmtime >/dev/null 2>&1; then
  cd "$HERE/../platodb"
  cargo build -q --locked --release -p platodb-cli --target wasm32-wasip2
  W=target/wasm32-wasip2/release/platodb.wasm
  wasmtime run "$W" debug memory 512
  echo "== a pool of 16,384 frames (64 MiB) in WebAssembly"
  wasmtime run "$W" debug memory 16384
else
  echo "wasmtime is not installed: skipped (chapter 2, section 2.3)"
fi
