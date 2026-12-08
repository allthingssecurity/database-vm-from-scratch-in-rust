#!/bin/sh
# Chapter 18 on your own machine. The social example writes every model
# of the app into one file: 100,000 users and their posts (tables), who
# follows whom (a graph over a table), profiles (a collection of JSON
# documents) and sessions (two key-value spaces). Then: the signature
# query, a join feeding a graph walk feeding document fields, as one
# statement, with its plan, its run, its program saved as assembly and
# verified, its reference-program run, and the same rows from plain
# joins; one sign-up as one transaction over four models (`platodb txn`),
# its program, and a sign-up that fails at its third request and leaves
# nothing. All of it on the native build and, with wasmtime on the PATH,
# on the wasm32-wasip2 build: the two outputs must be identical. Then,
# native only (they need two processes or two connections, and WASI has
# no file locks): the kill -9 loop of four-model transactions, and one
# snapshot against two round trips. Then the conformance suite on both
# builds, and, if SQLITE3 names a sqlite3 shell, the same query and the
# same sign-up in SQLite. WORK names the folder for the files (default:
# work/ here). KILLS sets the kill loop's kills (default 100).
set -e
HERE=$(cd "$(dirname "$0")" && pwd)
cd "$HERE/../platodb"
C="$PWD"
cargo build -q --locked --release -p platodb-cli -p platodb-conformance
cargo build -q --locked --release -p platodb --example social \
  --example snapshot
T="$C/target/release"
WORK=${WORK:-$HERE/work}
KILLS=${KILLS:-100}
rm -rf "$WORK"
mkdir -p "$WORK/native" "$WORK/wasm"
for d in native wasm; do
  cp "$HERE/signup.txt" "$HERE/signup-again.txt" "$WORK/$d/"
done

# The signature query, and the same rows from two joins of follows.
SIG=$(cat "$HERE/signature.sql")
JOINS=$(cat "$HERE/joins.sql")
COUNTS="SELECT count(*) FROM users; SELECT count(*) FROM follows;
SELECT count(*) FROM profiles"
NOVA="SELECT * FROM GRAPH_TABLE (social
  MATCH (n WHERE n.id = 100001)-[e]->(m)
  COLUMNS (n.name, e.since, m.name AS follows))"

# The same commands for both builds: $1 runs platodb, $2 the social
# example. Errors (stderr) are part of the story, so they go to the output.
story() {
  P=$1
  APP=$2
  echo "-- the social app: five tables and keyspaces, four models"
  $APP social.db 100000 . 2>&1
  $P check social.db 2>&1 | tail -1
  $P keyspaces social.db 2>&1
  echo "-- the signature query"
  $P sql social.db "EXPLAIN QUERY PLAN $SIG" 2>&1
  PLATODB_PAGES=1 $P sql social.db "$SIG" 2>&1
  $P sql social.db "EXPLAIN ANALYZE $SIG" 2>&1
  echo "-- its program, as assembly, verified and run"
  $P sql social.db "EXPLAIN $SIG" > signature.pasm 2>&1
  grep -c . signature.pasm
  grep -v '^\.reg' signature.pasm
  $P verify signature.pasm 2>&1
  $P run social.db signature.pasm 2>&1
  echo "-- the same with expand's reference program"
  PLATODB_REFERENCE=1 PLATODB_PAGES=1 $P sql social.db "$SIG" 2>&1
  echo "-- the same rows from joins of follows"
  $P sql social.db "EXPLAIN QUERY PLAN $JOINS" 2>&1
  PLATODB_PAGES=1 $P sql social.db "$JOINS" 2>&1
  echo "-- one sign-up, five requests, one transaction"
  $P txn social.db explain < signup.txt > signup.pasm 2>&1
  grep -v '^\.reg\|^\.param\|^\.const' signup.pasm
  $P verify signup.pasm 2>&1
  $P txn social.db < signup.txt 2>&1
  $P sql social.db "$NOVA" 2>&1
  $P sql social.db "SELECT doc FROM profiles WHERE id = 100001" 2>&1
  $P kv scan social.db user_sessions prefix 100001 2>&1
  $P sql social.db "$COUNTS" 2>&1
  echo "-- a sign-up that fails at its third request"
  $P txn social.db < signup-again.txt 2>&1 || true
  $P sql social.db "$COUNTS" 2>&1
  $P sql social.db "SELECT * FROM users WHERE id = 100002" 2>&1
  $P kv scan social.db user_sessions prefix 100002 2>&1
  $P check social.db 2>&1
}

echo "== native build"
(cd "$WORK/native" &&
  story "$T/platodb" "$T/examples/social") | tee "$WORK/story-native.txt"
W=
if command -v wasmtime >/dev/null 2>&1; then
  echo "== wasm32-wasip2 build under wasmtime"
  cargo build -q --locked --release --target wasm32-wasip2 \
    -p platodb-cli -p platodb-conformance
  cargo build -q --locked --release --target wasm32-wasip2 \
    -p platodb --example social
  W="$C/target/wasm32-wasip2/release"
  E="--env PLATODB_PAGES --env PLATODB_REFERENCE"
  (cd "$WORK/wasm" && story "wasmtime run --dir . $E $W/platodb.wasm" \
    "wasmtime run --dir . $W/examples/social.wasm") \
    > "$WORK/story-wasm.txt"
  cmp "$WORK/story-native.txt" "$WORK/story-wasm.txt" &&
    echo "the wasm32-wasip2 build printed the same $(wc -l \
      < "$WORK/story-wasm.txt" | tr -d ' ') lines"
  cmp "$WORK/native/social-sqlite.sql" "$WORK/wasm/social-sqlite.sql" &&
    echo "and wrote the same data for SQLite"
fi

cd "$WORK"
echo "== native only: kill -9, $KILLS times, during four-model transactions"
"$T/platodb" debug xcrash xcrash.db kills="$KILLS" seed=18 2>&1
"$T/platodb" check xcrash.db 2>&1

echo "== native only: one snapshot against two round trips"
cp native/social.db snapshot.db
"$T/examples/snapshot" snapshot.db 2>&1
"$T/platodb" check snapshot.db 2>&1 | tail -1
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
  echo "== the same in SQLite: tables, JSON, a recursive walk"
  "$SQLITE3" -version | cut -c1-20
  DB="$WORK/social.sqlite"
  "$SQLITE3" "$DB" < "$WORK/native/social-sqlite.sql" > /dev/null
  DB="$DB" "$SQLITE3" "$DB" < "$HERE/sqlite.sql" 2>&1 || true
else
  echo "SQLITE3 is not set: the SQLite comparison is skipped (README.md)"
fi
