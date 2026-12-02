#!/bin/sh
# Chapter 6: the write-ahead log. One put traced through the WAL; a writer
# killed with SIGKILL and the WAL it leaves; the kill -9 loop (500 kills);
# the crash test on the fault-injecting Vfs with 2,000 rounds; a million
# sessions in one transaction; the file the wasm build writes. Counts
# only: the kill loop's numbers depend on timing, the rest do not.
# WORK names the folder for the files (default: work/ here); on the lab
# VM it is on the local SSD: WORK=/mnt/ssd/ch06 ./run.sh
set -e
HERE=$(cd "$(dirname "$0")" && pwd)
cd "$HERE/../platodb"
cargo build -q --locked --release -p platodb-cli
P="$PWD/target/release/platodb"
WORK=${WORK:-$HERE/work}
rm -rf "$WORK"
mkdir -p "$WORK"
cd "$WORK"

echo "== one put, traced"
"$P" init t.db
PLATODB_TRACE=wal "$P" kv put t.db 1 10 "'one'"
"$P" inspect t.db | tail -3

echo "== a writer killed with SIGKILL, and the WAL it leaves"
"$P" init k.db >/dev/null
"$P" debug writer k.db > writer.log &
pid=$!
sleep 1
kill -9 $pid
wait $pid || echo "writer: killed (exit status $?)"
tail -n 2 writer.log
"$P" wal k.db
"$P" check k.db

echo "== the kill -9 loop: 500 kills"
"$P" init crashed.db >/dev/null
"$P" debug crash crashed.db kills=500
"$P" check crashed.db

echo "== the fault-injecting Vfs: 2,000 rounds of three crashes"
cd "$HERE/../platodb"
PLATODB_CRASHES=2000 cargo test -q --locked --release -p platodb-store \
  --test crash -- --nocapture
cd "$WORK"

echo "== a million sessions in one transaction"
"$P" init big.db >/dev/null
"$P" debug load big.db 1000000
"$P" check big.db

echo "== the file for the other OSes, and the same by the wasm build"
"$P" init interchange.db >/dev/null
"$P" debug load interchange.db 20000 >/dev/null
"$P" debug delete interchange.db 20000 50 >/dev/null
"$P" debug blob interchange.db photo 100000 >/dev/null
"$P" check interchange.db
if command -v wasmtime >/dev/null 2>&1; then
  cd "$HERE/../platodb"
  cargo build -q --locked --release -p platodb-cli --target wasm32-wasip2
  W="$PWD/target/wasm32-wasip2/release/platodb.wasm"
  cd "$WORK"
  wasmtime run --dir . "$W" init wasm-wal.db >/dev/null
  wasmtime run --dir . "$W" debug load wasm-wal.db 20000 >/dev/null
  wasmtime run --dir . "$W" debug delete wasm-wal.db 20000 50 >/dev/null
  wasmtime run --dir . "$W" debug blob wasm-wal.db photo 100000 >/dev/null
  cmp interchange.db wasm-wal.db &&
    echo "interchange.db and wasm-wal.db are identical"
  echo "-- the wasm build recovers the WAL the native kill loop left"
  cp crashed.db wasm-crashed.db
  cp crashed.db-wal wasm-crashed.db-wal
  wasmtime run --dir . "$W" check wasm-crashed.db
else
  echo "wasmtime is not installed: skipped (chapter 2, section 2.3)"
fi
