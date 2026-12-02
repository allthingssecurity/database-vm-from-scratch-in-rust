#!/bin/sh
# Chapter 5: the B+tree. The kv commands; a leaf page byte by byte; a small
# tree drawn; overflow pages and the free list; a million sessions in
# random and in sorted order, with and without the two split choices;
# deleting 90%; the model test with millions of operations; and, if a
# sqlite3 with dbstat is found ($SQLITE3 or sqlite3 on the PATH), SQLite
# with the same keys. Last, the wasm build writes the same file. All
# counts, no times.
set -e
HERE=$(cd "$(dirname "$0")" && pwd)
cd "$HERE/../platodb"
cargo build -q --locked --release -p platodb-cli
P="$PWD/target/release/platodb"
rm -rf "$HERE/work"
mkdir "$HERE/work"
cd "$HERE/work"

echo "== kv put, get, scan, del"
"$P" init kv.db >/dev/null
"$P" kv put kv.db 2 20
"$P" kv put kv.db 1 10 "'one'"
"$P" kv put kv.db 3 30
"$P" kv get kv.db 1
"$P" kv scan kv.db
"$P" kv scan kv.db from=2 reverse=yes
"$P" kv del kv.db 2
"$P" kv scan kv.db
echo "== the leaf page after the three puts (conformance/store/leaf.txt)"
"$P" init leaf.db >/dev/null
"$P" kv put leaf.db 2 20 >/dev/null
"$P" kv put leaf.db 1 10 "'one'" >/dev/null
"$P" kv put leaf.db 3 30 >/dev/null
"$P" debug dump leaf.db 4096 32
"$P" debug dump leaf.db 8160 32

echo "== 400 sessions: a tree of two levels"
"$P" init small.db >/dev/null
"$P" debug load small.db 400
"$P" debug tree small.db show=2

echo "== a value of 100,000 bytes: overflow pages, then the free list"
"$P" init blob.db >/dev/null
"$P" kv put blob.db alice 1
"$P" debug blob blob.db photo 100000
"$P" kv scan blob.db
"$P" debug check blob.db
"$P" kv del blob.db photo
"$P" debug check blob.db
"$P" debug blob blob.db photo2 20000
"$P" debug check blob.db

echo "== 1,000,000 sessions in random order"
"$P" init random.db >/dev/null
"$P" debug load random.db 1000000
"$P" debug tree random.db
"$P" debug check random.db
echo "== the same without suffix truncation"
"$P" init full-seps.db >/dev/null
"$P" debug load full-seps.db 1000000 truncate=no
"$P" debug tree full-seps.db
echo "== the same keys in sorted order"
"$P" init sorted.db >/dev/null
"$P" debug load sorted.db 1000000 order=sorted
"$P" debug tree sorted.db
echo "== sorted, every split at the middle"
"$P" init half.db >/dev/null
"$P" debug load half.db 1000000 order=sorted split=half
"$P" debug tree half.db
echo "== delete 90% of random.db, then put 500,000 new sessions"
cp random.db deleted.db
"$P" debug delete deleted.db 1000000 90
"$P" debug tree deleted.db
"$P" debug check deleted.db
"$P" debug load deleted.db 500000 seed=2
"$P" debug tree deleted.db
"$P" debug check deleted.db

echo "== the model test: 2,000,000 operations against BTreeMap"
cd "$HERE/../platodb"
PLATODB_OPS=2000000 cargo test -q --locked --release -p platodb-store \
  --test model -- --nocapture random
cargo test -q --locked --release -p platodb-store --test damaged -- \
  --nocapture
cd "$HERE/work"

echo "== SQLite with the same keys"
SQ=${SQLITE3:-sqlite3}
if command -v "$SQ" >/dev/null 2>&1 &&
   "$SQ" :memory: "SELECT count(*) FROM dbstat" >/dev/null 2>&1; then
  "$SQ" :memory: "SELECT 'sqlite ' || sqlite_version()"
  T="CREATE TABLE sessions(token TEXT PRIMARY KEY, user INTEGER,
     expires INTEGER) WITHOUT ROWID;"
  "$P" debug sessions 1000000 > random.sql
  "$P" debug sessions 1000000 order=sorted > sorted.sql
  echo "-- WITHOUT ROWID, random order"
  "$SQ" sq-random.db "$T"
  "$SQ" sq-random.db < random.sql
  "$SQ" sq-random.db < ../dbstat.sql
  echo "-- WITHOUT ROWID, sorted order"
  "$SQ" sq-sorted.db "$T"
  "$SQ" sq-sorted.db < sorted.sql
  "$SQ" sq-sorted.db < ../dbstat.sql
  echo "-- a rowid table with a UNIQUE token, random order"
  "$SQ" sq-rowid.db "CREATE TABLE sessions(token TEXT UNIQUE,
     user INTEGER, expires INTEGER);"
  "$SQ" sq-rowid.db < random.sql
  "$SQ" sq-rowid.db < ../dbstat.sql
  echo "-- WITHOUT ROWID, random order, then 90% deleted"
  cp sq-random.db sq-deleted.db
  "$P" debug sessions 1000000 delete=90 | "$SQ" sq-deleted.db
  "$SQ" sq-deleted.db < ../dbstat.sql
  echo "-- a value of 100,000 bytes"
  "$SQ" sq-blob.db "CREATE TABLE kv(k TEXT PRIMARY KEY, v BLOB)
     WITHOUT ROWID; INSERT INTO kv VALUES('photo', zeroblob(100000));"
  "$SQ" sq-blob.db < ../dbstat.sql
else
  echo "no sqlite3 with dbstat: skipped (set SQLITE3, see README.md)"
fi

echo "== the file for the other OSes: 20,000 sessions, half deleted, a blob"
"$P" init interchange.db >/dev/null
"$P" debug load interchange.db 20000 >/dev/null
"$P" debug delete interchange.db 20000 50 >/dev/null
"$P" debug blob interchange.db photo 100000 >/dev/null
"$P" debug check interchange.db
echo "== the same, written by the wasm build (wasm32-wasip2, wasmtime)"
if command -v wasmtime >/dev/null 2>&1; then
  cd "$HERE/../platodb"
  cargo build -q --locked --release -p platodb-cli --target wasm32-wasip2
  W="$PWD/target/wasm32-wasip2/release/platodb.wasm"
  cd "$HERE/work"
  wasmtime run --dir . "$W" init wasm-tree.db >/dev/null
  wasmtime run --dir . "$W" debug load wasm-tree.db 20000 >/dev/null
  wasmtime run --dir . "$W" debug delete wasm-tree.db 20000 50 >/dev/null
  wasmtime run --dir . "$W" debug blob wasm-tree.db photo 100000 >/dev/null
  cmp interchange.db wasm-tree.db &&
    echo "interchange.db and wasm-tree.db are identical"
else
  echo "wasmtime is not installed: skipped (chapter 2, section 2.3)"
fi
