#!/bin/sh
# Chapter 15 on your own machine. The users app of chapter 13 makes 1,000
# users; chapter 14's posts.sql adds 2,000 posts and follows.sql 2,998
# follows, a third of them of user 1. Then joins: the plan the planner
# picks (EXPLAIN QUERY PLAN), its estimates beside the real counts
# (EXPLAIN ANALYZE), the program of a hash join, every join method
# forced in turn (PLATODB_DISABLE), a plan before and after ANALYZE, the
# planner's mistake of the war story, a three-table join, a hash join
# that spills into batches, and a range seek. All of it on the native
# build and, with wasmtime on the PATH, on the wasm32-wasip2 build: the
# two outputs must be identical. Then four sqllogictest files (downloaded
# once into slt/, checked by SHA-256), the conformance suite on both
# builds, and, if SQLITE3 names a sqlite3 shell, the same joins in
# SQLite. WORK names the folder for the files (default: work/ here).
set -e
HERE=$(cd "$(dirname "$0")" && pwd)
cd "$HERE/../platodb"
C="$PWD"
cargo build -q --locked --release -p platodb-cli -p platodb-conformance
cargo build -q --locked --release -p platodb --example users
T="$C/target/release"
WORK=${WORK:-$HERE/work}
rm -rf "$WORK"
mkdir -p "$WORK/native" "$WORK/wasm"

TL="SELECT p.title FROM follows f JOIN posts p ON p.author = f.dst
  WHERE f.src = 42"
CEL="SELECT f.src, p.title FROM follows f JOIN posts p ON p.author = f.dst
  WHERE f.dst = 1"
WAR="SELECT u.name, p.title FROM users u, follows f, posts p
  WHERE u.id = 1 AND f.dst = u.id AND p.author = f.src"
WAR1="SELECT u.name, p.title FROM users u, follows f, posts p
  WHERE u.id = 1 AND f.dst = 1 AND p.author = f.src"
THREE="SELECT u.name, p.title FROM users u JOIN follows f ON f.src = u.id
  JOIN posts p ON p.author = u.id WHERE f.dst = 1 AND u.city = 'Pune'"
ALL="SELECT count(*), sum(f.src), sum(p.id) FROM follows f
  JOIN posts p ON p.author = f.dst"

# The same commands for both builds: $1 runs platodb, $2 the users app.
# Errors (stderr) are part of the story, so they go to the output.
story() {
  P=$1
  APP=$2
  echo "-- 1,000 users, 2,000 posts, 2,998 follows"
  $APP app.db users.sql 2>&1 | tail -1
  $P sql app.db < "$HERE/../ch14-indexes/posts.sql" 2>&1
  $P sql app.db < "$HERE/follows.sql" 2>&1
  echo "-- the posts of the people user 42 follows, no index on posts.author"
  $P sql app.db "EXPLAIN QUERY PLAN $TL" 2>&1
  PLATODB_PAGES=1 $P sql app.db "$TL" 2>&1 | tail -1
  $P sql app.db "EXPLAIN ANALYZE $TL" 2>&1 | tail -1
  $P sql app.db "EXPLAIN $TL" 2>&1 | grep -v '^\.reg'
  echo "-- the same, by nested loops only"
  PLATODB_DISABLE=hash $P sql app.db "EXPLAIN ANALYZE $TL" 2>&1
  echo "-- with an index on posts.author"
  $P sql app.db "CREATE INDEX posts_author ON posts (author)" 2>&1
  $P sql app.db "EXPLAIN ANALYZE $TL" 2>&1
  PLATODB_DISABLE=index $P sql app.db "EXPLAIN ANALYZE $TL" 2>&1
  echo "-- the followers of user 1 and their posts, before ANALYZE"
  $P sql app.db "EXPLAIN ANALYZE $CEL" 2>&1
  $P sql app.db "ANALYZE" 2>&1
  $P sql app.db "SELECT * FROM platodb_stat WHERE tbl = 'follows'
    AND col = 'dst'" 2>&1
  echo "-- after ANALYZE"
  $P sql app.db "EXPLAIN ANALYZE $CEL" 2>&1
  PLATODB_DISABLE=hash $P sql app.db "EXPLAIN ANALYZE $CEL" 2>&1
  echo "-- the same user 1, named through users"
  $P sql app.db "EXPLAIN ANALYZE $WAR" 2>&1
  PLATODB_DISABLE=index $P sql app.db "EXPLAIN ANALYZE $WAR" 2>&1
  $P sql app.db "EXPLAIN ANALYZE $WAR1" 2>&1
  echo "-- three tables"
  $P sql app.db "EXPLAIN ANALYZE $THREE" 2>&1
  echo "-- every follow with the posts of its user, in 4 MiB of query memory"
  $P sql app.db "EXPLAIN QUERY PLAN $ALL" 2>&1
  PLATODB_PAGES=1 $P sql app.db "$ALL" 2>&1
  echo "-- in 16 KiB, then in 16 KiB with the hash join forced"
  PLATODB_SORT_MEM=16384 $P sql app.db "EXPLAIN QUERY PLAN $ALL" 2>&1
  PLATODB_PAGES=1 PLATODB_SORT_MEM=16384 $P sql app.db "$ALL" 2>&1
  PLATODB_SORT_MEM=16384 PLATODB_DISABLE=index,nested \
    $P sql app.db "EXPLAIN ANALYZE $ALL" 2>&1
  PLATODB_PAGES=1 PLATODB_SORT_MEM=16384 PLATODB_DISABLE=index,nested \
    $P sql app.db "$ALL" 2>&1
  echo "-- a range of keys"
  $P sql app.db "EXPLAIN ANALYZE SELECT title FROM posts WHERE id > 1995" 2>&1
  $P sql app.db "EXPLAIN ANALYZE SELECT count(*) FROM follows
    WHERE src = 7 AND dst >= 2 AND dst < 500" 2>&1
}

echo "== native build"
(cd "$WORK/native" &&
  story "$T/platodb" "$T/examples/users") | tee "$WORK/story-native.txt"
W=
if command -v wasmtime >/dev/null 2>&1; then
  echo "== wasm32-wasip2 build under wasmtime"
  cargo build -q --locked --release --target wasm32-wasip2 \
    -p platodb-cli -p platodb-conformance
  cargo build -q --locked --release --target wasm32-wasip2 \
    -p platodb --example users
  W="$C/target/wasm32-wasip2/release"
  E="--env PLATODB_PAGES --env PLATODB_DISABLE --env PLATODB_SORT_MEM"
  (cd "$WORK/wasm" && story "wasmtime run --dir . $E $W/platodb.wasm" \
    "wasmtime run --dir . $W/examples/users.wasm") \
    > "$WORK/story-wasm.txt"
  cmp "$WORK/story-native.txt" "$WORK/story-wasm.txt" &&
    echo "the wasm32-wasip2 build printed the same $(wc -l \
      < "$WORK/story-wasm.txt" | tr -d ' ') lines"
fi

echo "== sqllogictest: chapter 14's three files and select5 (joins)"
SLT="$HERE/slt"
BASE=https://raw.githubusercontent.com/gregrahn/sqllogictest
BASE=$BASE/c93ac416f05635ff5cc490009add936d9753d01d/test
sha() {
  if command -v sha256sum >/dev/null 2>&1; then sha256sum "$1"
  else shasum -a 256 "$1"; fi | cut -c1-64
}
FILES=
for f in "index/delete/1/slt_good_0 delete_1 d9589860a9111f5abca7027c1b41fdcbc268d129748e788cd612905f09bce008" \
  "index/orderby/10/slt_good_0 orderby_10 803eaa3197d04e871be2b9be9763d3e1a64d2bfd4358852a5425b36dfe36165d" \
  "index/between/1/slt_good_0 between_1 1303814093ce3643286131731bb8d88877959ef5d61832bec329273476809256" \
  "select5 select5 049a5d0bf90999c56db2d5880ef28febdc88906526f87069cc96af9f84c99869"; do
  set -- $f
  name=$2.test
  mkdir -p "$SLT"
  if [ ! -f "$SLT/$name" ]; then
    curl -fsSL -o "$SLT/$name" "$BASE/$1.test" || rm -f "$SLT/$name"
  fi
  if [ -f "$SLT/$name" ] && [ "$(sha "$SLT/$name")" = "$3" ]; then
    FILES="$FILES $name"
  else
    echo "$name: not downloaded or not the expected file; skipped"
  fi
done
if [ -n "$FILES" ]; then
  (cd "$SLT" && "$T/platodb-conformance" --slt $FILES) |
    tee "$WORK/slt-native.txt"
  if [ -n "$W" ]; then
    (cd "$SLT" && wasmtime run --dir . "$W/platodb-conformance.wasm" \
      --slt $FILES) > "$WORK/slt-wasm.txt"
    cmp "$WORK/slt-native.txt" "$WORK/slt-wasm.txt" &&
      echo "the wasm32-wasip2 build gave the same counts"
  fi
fi

echo "== the conformance suite"
"$T/platodb-conformance" "$C/conformance" \
  --transcript "$WORK/suite-native.txt" | tail -2
if [ -n "$W" ]; then
  echo "== the same, wasm32-wasip2 build"
  wasmtime run --dir "$C/conformance::conformance" --dir "$WORK::work" \
    "$W/platodb-conformance.wasm" conformance \
    --transcript work/suite-wasm.txt | tail -2
  cmp "$WORK/suite-native.txt" "$WORK/suite-wasm.txt" &&
    echo "suite: native and wasm identical, $(wc -l \
      < "$WORK/suite-wasm.txt" | tr -d ' ') lines"
fi

if [ -n "$SQLITE3" ]; then
  echo "== the same joins in SQLite"
  "$SQLITE3" -version | cut -c1-20
  DB="$WORK/social.sqlite"
  "$SQLITE3" "$DB" < "$WORK/native/users.sql"
  sq() { "$SQLITE3" "$DB" "$@" 2>&1; }
  # The VM steps of one statement: SQLite's count of its instructions.
  steps() { printf '.stats vmstep\n%s;\n' "$1" | "$SQLITE3" "$DB" | tail -1; }
  sed 's/int PRIMARY KEY/INTEGER PRIMARY KEY/' \
    "$HERE/../ch14-indexes/posts.sql" | sq
  sq < "$HERE/follows.sql"
  echo "-- the posts of the people user 42 follows, no index on posts.author"
  sq "EXPLAIN QUERY PLAN $TL"
  steps "$TL"
  echo "-- with the index"
  sq "CREATE INDEX posts_author ON posts (author)"
  sq "EXPLAIN QUERY PLAN $TL"
  steps "$TL"
  echo "-- the followers of user 1 and their posts, before and after ANALYZE"
  sq "EXPLAIN QUERY PLAN $CEL"
  steps "$CEL"
  sq "ANALYZE"
  sq "SELECT * FROM sqlite_stat1"
  sq "EXPLAIN QUERY PLAN $CEL"
  steps "$CEL"
  echo "-- user 1 named through users"
  sq "EXPLAIN QUERY PLAN $WAR"
  steps "$WAR"
  echo "-- three tables, and every follow with the posts of its user"
  sq "EXPLAIN QUERY PLAN $THREE"
  steps "$THREE"
  sq "EXPLAIN QUERY PLAN $ALL"
  sq "$ALL"
  steps "$ALL"
else
  echo "SQLITE3 is not set: the SQLite comparison is skipped (README.md)"
fi
