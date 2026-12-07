#!/bin/sh
# Chapter 12 on your own machine. Keyspaces made with a schema and kept
# in the catalog; requests of the key-value front end from the command
# line; the programs they compile to (explain); a program that tries to
# write the catalog; a keyspace dropped; then the sessions app, a Rust
# program on the library API. All of it runs on the native build and,
# with wasmtime on the PATH, on the wasm32-wasip2 build, and the two
# outputs must be identical. Then the conformance suite on both builds,
# and, if SQLITE3 names a sqlite3 shell, the same keyspaces as SQLite
# tables. WORK names the folder for the files (default: work/ here).
set -e
HERE=$(cd "$(dirname "$0")" && pwd)
cd "$HERE/../platodb"
C="$PWD"
cargo build -q --locked --release -p platodb-cli -p platodb-conformance
cargo build -q --locked --release -p platodb --example sessions
T="$C/target/release"
WORK=${WORK:-$HERE/work}
rm -rf "$WORK"
mkdir -p "$WORK/native" "$WORK/wasm"
for d in native wasm; do cp "$HERE/catalog.pasm" "$WORK/$d"; done
TOKEN="'QaZ_4Y7kvR2OljSc6BiXEs'"

# The same commands for both builds: $1 runs platodb, $2 the sessions
# app. Errors (stderr) are part of the story, so they go to the output.
story() {
  P=$1
  APP=$2
  echo "-- keyspaces in the catalog"
  $P init social.db 2>&1
  $P keyspace create social.db sessions key=text value=int,timestamp 2>&1
  $P keyspace create social.db user_sessions key=int,text 2>&1
  $P keyspaces social.db 2>&1
  $P catalog social.db 2>&1
  echo "-- requests of the key-value front end"
  $P kv batch social.db put sessions "$TOKEN" 42 ts:1796515200000000 \; \
    put user_sessions 42 "$TOKEN" 2>&1
  $P kv put social.db sessions "'Qb'" 7 ts:1796169600000001 2>&1
  $P kv get social.db sessions "$TOKEN" 2>&1
  $P kv scan social.db user_sessions prefix 42 2>&1
  $P kv del social.db sessions "'Qb'" 2>&1
  $P kv put social.db sessions 1 2 3 2>&1 || true
  $P explain social.db get orders 2>&1 || true
  echo "-- the programs they compile to"
  $P explain social.db get sessions 2>&1
  $P explain social.db put sessions 2>&1 | tail -7
  $P explain social.db scan user_sessions prefix 42 limit 10 2>&1 | tail -17
  echo "-- the catalog is read-only to programs"
  $P verify catalog.pasm 2>&1 || true
  echo "-- a keyspace dropped"
  $P keyspace drop social.db user_sessions 2>&1
  $P keyspaces social.db 2>&1
  $P check social.db 2>&1 | tail -1
  echo "-- the sessions app"
  $APP app.db 2>&1
  $P keyspaces app.db 2>&1
  $P check app.db 2>&1 | tail -1
}

echo "== native build"
(cd "$WORK/native" &&
  story "$T/platodb" "$T/examples/sessions") | tee "$WORK/story-native.txt"
if command -v wasmtime >/dev/null 2>&1; then
  echo "== wasm32-wasip2 build under wasmtime"
  cargo build -q --locked --release --target wasm32-wasip2 \
    -p platodb-cli -p platodb-conformance
  cargo build -q --locked --release --target wasm32-wasip2 \
    -p platodb --example sessions
  W="$C/target/wasm32-wasip2/release"
  (cd "$WORK/wasm" && story "wasmtime run --dir . $W/platodb.wasm" \
    "wasmtime run --dir . $W/examples/sessions.wasm") \
    > "$WORK/story-wasm.txt"
  cmp "$WORK/story-native.txt" "$WORK/story-wasm.txt" &&
    echo "the wasm32-wasip2 build printed the same $(wc -l \
      < "$WORK/story-wasm.txt" | tr -d ' ') lines"
fi

echo "== the conformance suite"
"$T/platodb-conformance" "$C/conformance" \
  --transcript "$WORK/suite-native.txt" | tail -5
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
  echo "== the same keyspaces as SQLite tables"
  "$SQLITE3" -version | cut -c1-20
  "$SQLITE3" :memory: < "$HERE/sqlite.sql" 2>&1
else
  echo "SQLITE3 is not set: the SQLite comparison is skipped (README.md)"
fi
