#!/bin/sh
# Chapter 19 on your own machine. The social example of chapter 18
# writes 100,000 users and 249,840 posts. One post inserted, and the
# pages its commit wrote. Four questions about many posts and one about
# one post (analytics.sql), each with its plan and its counts, on the
# rows; the posts given a column copy (ALTER TABLE ... SET (layout =
# columnar)), what the copy holds, the same questions on it, the
# program of one as assembly, verified and run, and the same insert
# again. Then the layout policy on users (policy.sql) and a check of
# the file. Then the lineitem example (600,000 lines of 150,000 orders)
# and two questions derived from TPC-H's Q1 and Q6 (tpch.sql), on the
# rows and on a column copy. All of it on the native build and, with wasmtime on the
# PATH, on the wasm32-wasip2 build: the two outputs must be identical.
# Then, native only, the kill -9 loop of chapter 14 on a table with a
# column copy; the conformance suite on both builds; and, if SQLITE3 or
# DUCKDB names a shell, the same questions there (sqlite.sql,
# duckdb.sql). WORK names the folder for the files (default: work/
# here). KILLS sets the kill loop's kills (default 100).
set -e
HERE=$(cd "$(dirname "$0")" && pwd)
cd "$HERE/../platodb"
C="$PWD"
cargo build -q --locked --release -p platodb-cli -p platodb-conformance
cargo build -q --locked --release -p platodb --example social \
  --example lineitem
T="$C/target/release"
WORK=${WORK:-$HERE/work}
KILLS=${KILLS:-100}
rm -rf "$WORK"
mkdir -p "$WORK/native" "$WORK/wasm"
for d in native wasm; do
  cp "$HERE/policy.sql" "$WORK/$d/"
done
INS1="INSERT INTO posts VALUES (249841, 77, TIMESTAMP '2026-12-06 09:00:00', 'new photo')"
INS2="INSERT INTO posts VALUES (249842, 77, TIMESTAMP '2026-12-06 09:05:00', 'new photo')"

# Each question of a file ($2: analytics.sql, tpch.sql) on a database
# ($3): its plan, then its run with counts.
questions() {
  grep -v '^--' "$HERE/$2" | while IFS= read -r q; do
    $1 sql "$3" "EXPLAIN QUERY PLAN $q" < /dev/null 2>&1
    PLATODB_PAGES=1 $1 sql "$3" "$q" < /dev/null 2>&1
  done
}

# The same commands for both builds: $1 runs platodb, $2 the social
# example. Errors (stderr) are part of the story, so they go to the output.
story() {
  P=$1
  L=$3
  echo "-- the social app"
  $2 social.db 100000 . 2>&1
  echo "-- one post inserted: the pages its commit wrote"
  PLATODB_TRACE=txn $P sql social.db "$INS1" 2>&1 | grep 'commit,'
  echo "-- the questions, on the rows"
  questions "$P" analytics.sql social.db
  echo "-- the posts get a column copy, in the same file"
  $P sql social.db "ALTER TABLE posts SET (layout = columnar)" 2>&1
  $P keyspaces social.db 2>&1 | grep posts
  $P columns social.db posts 2>&1
  echo "-- the same questions, on the column copy"
  questions "$P" analytics.sql social.db
  echo "-- one of them as a program: assembly, verified, run"
  Q2=$(grep -v '^--' "$HERE/analytics.sql" | sed -n 2p)
  $P sql social.db "EXPLAIN $Q2" > count.pasm 2>&1
  grep -v '^\.reg' count.pasm
  $P verify count.pasm 2>&1
  $P run social.db count.pasm 2>&1
  echo "-- one post inserted, with the copy"
  PLATODB_TRACE=txn $P sql social.db "$INS2" 2>&1 | grep 'commit,'
  $P columns social.db posts 2>&1 | sed -n 2p
  echo "-- the layout policy: users"
  PLATODB_PAGES=1 $P sql social.db < policy.sql 2>&1
  $P check social.db 2>&1
  echo "-- lineitem: Q1 and Q6 derived from TPC-H, on the rows"
  $L lineitem.db 150000 . 2>&1
  questions "$P" tpch.sql lineitem.db
  echo "-- the same on a column copy"
  $P sql lineitem.db "ALTER TABLE lineitem SET (layout = columnar)" 2>&1
  $P columns lineitem.db lineitem 2>&1
  questions "$P" tpch.sql lineitem.db
  $P check lineitem.db 2>&1
}

echo "== native build"
(cd "$WORK/native" && story "$T/platodb" "$T/examples/social" \
  "$T/examples/lineitem") |
  tee "$WORK/story-native.txt"
W=
if command -v wasmtime >/dev/null 2>&1; then
  echo "== wasm32-wasip2 build under wasmtime"
  cargo build -q --locked --release --target wasm32-wasip2 \
    -p platodb-cli -p platodb-conformance
  cargo build -q --locked --release --target wasm32-wasip2 \
    -p platodb --example social --example lineitem
  W="$C/target/wasm32-wasip2/release"
  E="--env PLATODB_PAGES --env PLATODB_TRACE"
  (cd "$WORK/wasm" && story "wasmtime run --dir . $E $W/platodb.wasm" \
    "wasmtime run --dir . $W/examples/social.wasm" \
    "wasmtime run --dir . $W/examples/lineitem.wasm") \
    > "$WORK/story-wasm.txt"
  cmp "$WORK/story-native.txt" "$WORK/story-wasm.txt" &&
    echo "the wasm32-wasip2 build printed the same $(wc -l \
      < "$WORK/story-wasm.txt" | tr -d ' ') lines"
fi

cd "$WORK"
echo "== native only: kill -9, $KILLS times, a table with a column copy"
"$T/platodb" debug sqlcrash crash.db kills="$KILLS" seed=19 \
  layout=columnar 2>&1
"$T/platodb" check crash.db 2>&1
"$T/platodb" columns crash.db t 2>&1
cd "$C"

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
  echo "== the same questions in SQLite (rows only)"
  "$SQLITE3" -version | cut -c1-20
  DB="$WORK/social.sqlite"
  "$SQLITE3" "$DB" < "$WORK/native/social-sqlite.sql" > /dev/null
  (cd "$WORK/native" && "$SQLITE3" "$DB" < "$HERE/sqlite-load.sql")
  "$SQLITE3" "$DB" < "$HERE/sqlite.sql" 2>&1
else
  echo "SQLITE3 is not set: the SQLite comparison is skipped (README.md)"
fi
if [ -n "$DUCKDB" ]; then
  echo "== the same questions in DuckDB (columns only)"
  "$DUCKDB" -no-agent --version
  (cd "$WORK/native" && rm -f posts.duckdb &&
    "$DUCKDB" -no-agent posts.duckdb < "$HERE/duckdb.sql" 2>&1)
else
  echo "DUCKDB is not set: the DuckDB comparison is skipped (README.md)"
fi
