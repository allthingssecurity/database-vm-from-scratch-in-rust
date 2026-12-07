#!/bin/sh
# Chapter 13 on your own machine. A table made with CREATE TABLE and kept
# in the catalog; rows and queries in SQL (platodb sql); the programs
# they compile to (EXPLAIN); errors with the caret under the place; then
# the users app, a Rust program on the library API: 1,000 users through
# one prepared INSERT, a lookup, a scan, a step that stops at each row.
# All of it runs on the native build and, with wasmtime on the PATH, on
# the wasm32-wasip2 build, and the two outputs must be identical. Then
# the conformance suite on both builds, and, if SQLITE3 names a sqlite3
# shell, the same 1,000 users in SQLite. WORK names the folder for the
# files (default: work/ here).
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
for d in native wasm; do cp "$HERE/social.sql" "$WORK/$d"; done

# The same commands for both builds: $1 runs platodb, $2 the users app.
# Errors (stderr) are part of the story, so they go to the output.
story() {
  P=$1
  APP=$2
  echo "-- a table, made with CREATE TABLE"
  $P init social.db 2>&1
  $P sql social.db "CREATE TABLE users (id int PRIMARY KEY, name text,
    city text, joined timestamp)" 2>&1
  $P catalog social.db 2>&1
  echo "-- rows and queries"
  $P sql social.db < social.sql 2>&1
  echo "-- the programs they compile to"
  $P sql social.db "EXPLAIN SELECT name FROM users WHERE city = 'Pune'" 2>&1
  $P sql social.db "EXPLAIN SELECT name FROM users WHERE id = 3" 2>&1 |
    tail -10
  echo "-- errors"
  $P sql social.db "SELECT name FORM users" 2>&1 || true
  $P sql social.db "SELECT nmae FROM users" 2>&1 || true
  $P sql social.db "SELECT name FROM users WHERE city = 1" 2>&1 || true
  $P sql social.db "INSERT INTO users VALUES (3, 'Kay', 'Pune', 'soon')" \
    2>&1 || true
  $P sql social.db "INSERT INTO users VALUES (6, 'Kay', 'Pune', NULL),
    (3, 'Twice', 'Pune', NULL); SELECT name FROM users WHERE id = 6" \
    2>&1 || true
  $P check social.db 2>&1 | tail -1
  echo "-- the users app"
  $APP app.db users.sql 2>&1
  $P sql app.db "SELECT name FROM users WHERE city = 'Pune'" 2>&1 | tail -1
  $P check app.db 2>&1 | tail -1
}

echo "== native build"
(cd "$WORK/native" &&
  story "$T/platodb" "$T/examples/users") | tee "$WORK/story-native.txt"
if command -v wasmtime >/dev/null 2>&1; then
  echo "== wasm32-wasip2 build under wasmtime"
  cargo build -q --locked --release --target wasm32-wasip2 \
    -p platodb-cli -p platodb-conformance
  cargo build -q --locked --release --target wasm32-wasip2 \
    -p platodb --example users
  W="$C/target/wasm32-wasip2/release"
  (cd "$WORK/wasm" && story "wasmtime run --dir . $W/platodb.wasm" \
    "wasmtime run --dir . $W/examples/users.wasm") \
    > "$WORK/story-wasm.txt"
  cmp "$WORK/story-native.txt" "$WORK/story-wasm.txt" &&
    echo "the wasm32-wasip2 build printed the same $(wc -l \
      < "$WORK/story-wasm.txt" | tr -d ' ') lines"
  cmp "$WORK/native/users.sql" "$WORK/wasm/users.sql" &&
    echo "and wrote the same users.sql"
fi

echo "== the conformance suite"
"$T/platodb-conformance" "$C/conformance" \
  --transcript "$WORK/suite-native.txt" | tail -7
if [ -n "$W" ]; then
  echo "== the same, wasm32-wasip2 build"
  cd "$C"
  wasmtime run --dir "$C/conformance::conformance" --dir "$WORK::work" \
    "$W/platodb-conformance.wasm" conformance \
    --transcript work/suite-wasm.txt | tail -2
  cmp "$WORK/suite-native.txt" "$WORK/suite-wasm.txt" &&
    echo "suite: native and wasm identical, $(wc -l \
      < "$WORK/suite-wasm.txt" | tr -d ' ') lines"
fi

if [ -n "$SQLITE3" ]; then
  echo "== the same 1,000 users in SQLite"
  "$SQLITE3" -version | cut -c1-20
  "$SQLITE3" "$WORK/users.sqlite" < "$WORK/native/users.sql"
  printf '.stats vmstep\nSELECT name FROM users WHERE city = %s;\n' \
    "'Pune'" | "$SQLITE3" "$WORK/users.sqlite" | tail -1
  "$SQLITE3" "$WORK/users.sqlite" < "$HERE/sqlite.sql" 2>&1 || true
else
  echo "SQLITE3 is not set: the SQLite comparison is skipped (README.md)"
fi
