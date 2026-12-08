#!/bin/sh
# Chapter 25 on your own machine. The pipeline plugin compiles requests
# in its own language to platodb assembly; platodb verifies, admits and
# runs them on the social app (10,000 users), and SQL's GRAPH_TABLE
# gives the same rows. Then four plugins that misbehave: one loops, one
# reads outside its memory, one asks for a gigabyte, one hands back
# programs that write, read login tokens, or use a cursor it never
# opened. Each is stopped with an error, and the database checks clean
# and answers as before. Then the conformance suite, interpreted and
# compiled (and, with wasmtime on the PATH, under the wasm32-wasip2
# build), and the whole workspace counted: lines, unsafe blocks, sizes.
# Counts only; nothing here is timed. WORK names the folder for the
# files (default: work/ here).
set -e
HERE=$(cd "$(dirname "$0")" && pwd)
cd "$HERE/../platodb"
C="$PWD"
T="$C/target/release"
WORK=${WORK:-$HERE/work}
rm -rf "$WORK"
mkdir -p "$WORK"
cargo build -q --locked --release -p platodb-cli
cp "$T/platodb" "$WORK/platodb-plain"
cargo build -q --locked --release -p platodb-cli --features jit
cp "$T/platodb" "$WORK/platodb-jit"
cargo build -q --locked --release -p platodb-cli -p platodb-conformance \
  --features platodb-cli/plugin,jit
cargo build -q --locked --release -p platodb --example social
(cd "$HERE/plugins" &&
  cargo build -q --locked --release --target wasm32-unknown-unknown)
W="$HERE/plugins/target/wasm32-unknown-unknown/release"
for p in pipeline spin snoop hog liar; do cp "$W/$p.wasm" "$WORK/"; done
P="$T/platodb"
cd "$WORK"
# The story's counts are the interpreter's; the suite below runs both.
export PLATODB_JIT=off

echo "== the plugins"
wc -c pipeline.wasm spin.wasm snoop.wasm hog.wasm liar.wasm
echo "== the social app, 10,000 users"
"$T/examples/social" social.db 10000 2>&1 | tail -1

Q="users | where id = 42 | follow follows | where city = 'Pune'"
Q="$Q | select name, city"
echo "== a pipeline: its program"
"$P" plugin explain social.db pipeline.wasm "$Q" > pipeline.pasm
cat pipeline.pasm
echo "== run, with what the plugin was shown and what it cost"
PLATODB_TRACE=plugin "$P" plugin social.db pipeline.wasm "$Q" 2>&1
echo "== the same question in SQL"
"$P" sql social.db "SELECT g.name, g.city FROM GRAPH_TABLE (social
  MATCH (a WHERE a.id = 42)-[IS follows]->(x)
  COLUMNS (x.name AS name, x.city AS city)) g WHERE g.city = 'Pune'" 2>&1
echo "== two hops, and a scan"
TWO="users | where id = 42 | follow follows | follow follows"
"$P" plugin social.db pipeline.wasm \
  "$TWO | where city = 'Pune' | select id, name" 2>&1
"$P" plugin social.db pipeline.wasm \
  "users | where city = 'Tartu' | where id < 60 | select id, name" 2>&1
echo "== mistakes in a request"
"$P" plugin social.db pipeline.wasm "users | wher city = 'Pune'" 2>&1 || true
"$P" plugin social.db pipeline.wasm "users | where joined > 5" 2>&1 || true
"$P" plugin social.db pipeline.wasm "posts | follow follows" 2>&1 || true

echo "== plugins that misbehave"
for p in spin snoop hog; do
  "$P" plugin social.db $p.wasm "users | where city = 'Pune'" 2>&1 || true
done
for r in wipe tokens peek; do
  "$P" plugin social.db liar.wasm $r 2>&1 || true
done
echo "-- the database after them"
"$P" check social.db 2>&1 | tail -1
"$P" sql social.db "SELECT count(*) FROM users" 2>&1 | tail -2
"$P" plugin social.db pipeline.wasm "$Q" 2>&1

echo "== the conformance suite, interpreted, then compiled"
PLATODB_JIT=off "$T/platodb-conformance" "$C/conformance" \
  --transcript suite-off.txt | tail -3
PLATODB_JIT=always "$T/platodb-conformance" "$C/conformance" \
  --transcript suite-jit.txt | tail -3
cmp suite-off.txt suite-jit.txt &&
  echo "interpreted and compiled: the same $(wc -l < suite-jit.txt |
    tr -d ' ') lines"
if command -v wasmtime >/dev/null 2>&1; then
  echo "-- the same suite, wasm32-wasip2 build (interpreted)"
  (cd "$C" && cargo build -q --locked --release --target wasm32-wasip2 \
    -p platodb-conformance)
  wasmtime run --dir "$C/conformance::conformance" --dir "$WORK::work" \
    "$C/target/wasm32-wasip2/release/platodb-conformance.wasm" conformance \
    --transcript work/suite-wasm.txt | tail -3
  cmp suite-jit.txt suite-wasm.txt &&
    echo "native compiled and wasm interpreted: the same lines"
fi

echo "== the whole machine, counted"
cd "$C"
for c in platodb-*/ platodb/; do
  n=$(find "$c" -name '*.rs' -not -path '*/target/*' | xargs cat | wc -l)
  echo "${c%/} $(echo $n)"
done
n=$(find platodb-* platodb -name '*.rs' | xargs cat | wc -l | tr -d ' ')
echo "all $n lines of Rust"
echo "$(find conformance -type f | wc -l | tr -d ' ') conformance files"
echo "-- unsafe blocks, SAFETY comments and unsafe functions, by file"
for f in $(grep -rl --include='*.rs' 'unsafe' platodb-* platodb | sort); do
  b=$(grep -c 'unsafe {' "$f" || true)
  [ "$b" = 0 ] && continue
  echo "$f: $b blocks, $(grep -c 'SAFETY:' "$f") SAFETY comments," \
    "$(grep -cE 'unsafe (extern|fn|impl)' "$f") unsafe functions"
done
echo "-- clippy: unsafe blocks without a SAFETY comment"
cargo clippy -q --locked -p platodb -p platodb-store --features platodb/capi \
  -- -A clippy::all -W clippy::undocumented_unsafe_blocks 2>&1 |
  grep -c '^warning' || true
echo "-- crates whose root forbids unsafe code, and those that deny it"
grep -l 'forbid(unsafe_code)' platodb*/src/lib.rs platodb*/src/main.rs |
  cut -d/ -f1 | sort -u | tr '\n' ' '
echo
grep -l 'deny(unsafe_code)' platodb*/src/lib.rs | cut -d/ -f1 | tr '\n' ' '
echo
echo "-- the command line: plain, with the JIT, with the JIT and plugins"
wc -c "$WORK/platodb-plain" "$WORK/platodb-jit" "$P" |
  sed "s|$WORK/||;s|$T/||"
