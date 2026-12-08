#!/bin/sh
# Chapter 24 on your own machine: platodb tested as serious databases
# are, in counts. 20,000 random queries, each checked by three oracles
# that need no other database (TLP, NoREC, LIMIT); 2,000 random
# databases compared statement by statement with SQLite 3.54.1 (built
# in), and with PostgreSQL when PG names a connection (psql's
# conninfo, for example PG="host=/tmp port=5432 user=postgres");
# the property tests; 200 rounds of the deterministic simulation (SQL
# on a disk that fails and loses power); 100 rounds of three connections
# checked against a model of the isolation rules; the fuzzer's seed
# inputs and the inputs kept in fuzz/regress/ replayed; the conformance
# suite with chapter 24's cases. With wasmtime on the PATH, the same
# random queries on the wasm32-wasip2 build: the same transcript bytes.
# The same queries with the JIT compiling every program, too. The
# fuzzing itself (fuzz.sh) and sqllogictest at scale (slt.sh) are
# longer: README.md. WORK names the folder for the files (default:
# work/ here).
set -e
HERE=$(cd "$(dirname "$0")" && pwd)
cd "$HERE/../platodb"
C="$PWD"
T="$C/target/release"
WORK=${WORK:-$HERE/work}
rm -rf "$WORK/run"
mkdir -p "$WORK/run"
cargo build -q --locked --release -p platodb-cli -p platodb-conformance \
  --features jit
cargo build -q --locked --release -p platodb-conformance --example versus \
  --example seeds
cd "$WORK/run"

echo "== 20,000 random queries, seed 1, three oracles"
PLATODB_JIT=off "$T/platodb-conformance" --random-sql 20000 1 random.txt

echo "== the same queries with every program compiled by the JIT"
PLATODB_JIT=always "$T/platodb-conformance" --random-sql 20000 1 \
  random-jit.txt | tail -1
cmp random.txt random-jit.txt &&
  echo "interpreted and compiled: the same $(wc -l < random.txt |
    tr -d ' ') lines"
if command -v wasmtime >/dev/null 2>&1; then
  echo "== the same queries, wasm32-wasip2 build"
  (cd "$C" && cargo build -q --locked --release --target wasm32-wasip2 \
    -p platodb-conformance)
  wasmtime run --dir . \
    "$C/target/wasm32-wasip2/release/platodb-conformance.wasm" \
    --random-sql 20000 1 random-wasm.txt | tail -1
  cmp random.txt random-wasm.txt &&
    echo "native and wasm32-wasip2: the same lines"
fi

echo "== 2,000 random databases against SQLite${PG:+ and PostgreSQL}, seed 24"
"$T/examples/versus" 2000 24 ${PG:+"pg=$PG"}

echo "== property tests (proptest)"
(cd "$C" && cargo test -q --locked --release -p platodb-conformance \
  --test props 2>&1 | grep -E "^test |test result")

echo "== the deterministic simulation: 200 rounds, seed 1"
"$T/platodb-conformance" --sim 200 1

echo "== three connections against a model of isolation: 100 rounds, seed 24"
"$T/platodb-conformance" --txn-model 100 24 .

echo "== the fuzz targets' seed inputs and the inputs kept in fuzz/regress"
"$T/examples/seeds" seeds
(cd "$C" && FUZZ_INPUTS="$WORK/run/seeds" cargo test -q --locked \
  --release -p platodb-conformance --test fuzzed -- --nocapture 2>&1 |
  grep -E "replayed|more from|test result" | sed "s|$WORK/run/||")

echo "== the conformance suite, with sql/found.sql"
"$T/platodb-conformance" "$C/conformance" --transcript suite.txt | tail -3
