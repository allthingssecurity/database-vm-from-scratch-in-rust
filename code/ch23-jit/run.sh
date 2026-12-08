#!/bin/sh
# Chapter 23 on your own machine: the JIT, the group table and the top-N
# sorter, in counts. sum.pasm interpreted and compiled, with the
# WebAssembly the JIT wrote for it, and a fuel limit that stops both at
# the same instruction; the conformance suite interpreted and compiled
# (natively; and, with wasmtime on the PATH, interpreted by the
# wasm32-wasip2 build, which cannot compile); 10,000 random programs
# both ways; chapter 19's Q1 and Q6 on lineitem, on the rows and on a
# column copy, with chapter 19's plan (PLATODB_DISABLE=hashagg) and
# chapter 23's, each interpreted and compiled; chapter 19's top three
# texts with and without the group table and the top-N sorter; what
# compiling costs, in counts; the binary's size with and without the
# JIT. Then, if BROWSERS names browsers and Node.js is installed (with
# chapter 20's install.sh), the suite in each browser, compiled and not.
# WORK names the folder for the files (default: work/ here).
set -e
HERE=$(cd "$(dirname "$0")" && pwd)
cd "$HERE/../platodb"
C="$PWD"
T="$C/target/release"
WORK=${WORK:-$HERE/work}
rm -rf "$WORK"
mkdir -p "$WORK"
# The command line without the JIT first, for its size; then with it.
cargo build -q --locked --release -p platodb-cli
cp "$T/platodb" "$WORK/platodb-without-jit"
cargo build -q --locked --release -p platodb-cli -p platodb-conformance \
  --features jit
cargo build -q --locked --release -p platodb --example social \
  --example lineitem
cargo build -q --locked --release -p platodb-jit --example diff \
  --example wat --example cost
P="$T/platodb"
cd "$WORK"
cp "$HERE/sum.pasm" .

echo "== platodb with the JIT"
"$P" --version
echo "== sum.pasm: interpreted, then compiled"
"$P" init sum.db
PLATODB_JIT=off "$P" run sum.db sum.pasm 2>&1
PLATODB_TRACE=jit PLATODB_JIT=always "$P" run sum.db sum.pasm 2>&1
echo "-- fuel for 1,000 instructions, both ways"
PLATODB_FUEL=1000 PLATODB_JIT=off "$P" run sum.db sum.pasm 2>&1 || true
PLATODB_FUEL=1000 PLATODB_JIT=always "$P" run sum.db sum.pasm 2>&1 || true
echo "== the WebAssembly the JIT wrote for sum.pasm (sum.wat)"
"$T/examples/wat" sum.pasm > sum.wat
head -1 sum.wat
echo "$(wc -l < sum.wat | tr -d ' ') lines"

echo "== the conformance suite, interpreted, then compiled"
PLATODB_JIT=off "$T/platodb-conformance" "$C/conformance" \
  --transcript suite-off.txt | tail -3
PLATODB_JIT=always "$T/platodb-conformance" "$C/conformance" \
  --transcript suite-jit.txt | tail -3
cmp suite-off.txt suite-jit.txt &&
  echo "interpreted and compiled: the same $(wc -l < suite-jit.txt |
    tr -d ' ') lines"
if command -v wasmtime >/dev/null 2>&1; then
  echo "== the same suite, wasm32-wasip2 build (interpreted only)"
  (cd "$C" && cargo build -q --locked --release --target wasm32-wasip2 \
    -p platodb-conformance)
  wasmtime run --dir "$C/conformance::conformance" --dir "$WORK::work" \
    "$C/target/wasm32-wasip2/release/platodb-conformance.wasm" conformance \
    --transcript work/suite-wasm.txt | tail -2
  cmp suite-jit.txt suite-wasm.txt &&
    echo "native compiled and wasm interpreted: the same lines"
fi

echo "== 10,000 random programs, interpreted and compiled"
"$T/examples/diff" 10000 23

echo "== lineitem: Q1 and Q6 derived from TPC-H (chapter 19)"
"$T/examples/lineitem" lineitem.db 150000 . 2>&1 | tail -2
rm -f lineitem.tsv
tpch() {
  grep -v '^--' "$HERE/../ch19-columns/tpch.sql" | while IFS= read -r q; do
    "$P" sql lineitem.db "EXPLAIN QUERY PLAN $q" < /dev/null 2>&1
    echo "-- chapter 19's plan (PLATODB_DISABLE=hashagg), interpreted"
    PLATODB_DISABLE=hashagg PLATODB_JIT=off PLATODB_PAGES=1 \
      "$P" sql lineitem.db "$q" < /dev/null 2>&1 | tail -1
    echo "-- this plan, interpreted"
    PLATODB_JIT=off PLATODB_PAGES=1 "$P" sql lineitem.db "$q" \
      < /dev/null > out-off.txt 2>&1
    tail -1 out-off.txt
    echo "-- this plan, compiled after 60,000 instructions (the default)"
    PLATODB_TRACE=jit PLATODB_PAGES=1 "$P" sql lineitem.db "$q" \
      < /dev/null > out-jit.txt 2>&1
    grep -v '^(' out-jit.txt | grep -v '^columns'
    grep '^(' out-off.txt > rows-off.txt
    grep '^(' out-jit.txt > rows-jit.txt
    cmp rows-off.txt rows-jit.txt &&
      echo "interpreted and compiled: the same rows, bit for bit"
  done
}
echo "-- on the rows"
tpch
"$P" sql lineitem.db "ALTER TABLE lineitem SET (layout = columnar)" 2>&1
echo "-- on the column copy"
tpch
echo "-- Q1's program, assembled from EXPLAIN: what compiling it takes"
Q1=$(grep -v '^--' "$HERE/../ch19-columns/tpch.sql" | sed -n 1p)
"$P" sql lineitem.db "EXPLAIN $Q1" > q1.pasm 2>&1
"$T/examples/cost" sum.pasm q1.pasm

echo "== the top three texts of this week (chapter 19), social example"
"$T/examples/social" social.db 100000 . > /dev/null 2>&1
rm -f ./*.tsv
Q=$(grep -v '^--' "$HERE/../ch19-columns/analytics.sql" | sed -n 4p)
"$P" sql social.db "EXPLAIN QUERY PLAN $Q" 2>&1
for d in hashagg,topn hashagg topn none; do
  echo "-- PLATODB_DISABLE=$d"
  PLATODB_DISABLE=${d#none} PLATODB_JIT=off \
    PLATODB_PAGES=1 "$P" sql social.db "$Q" 2>&1 | tail -1
done

echo "== the command line's size, without and with the JIT"
wc -c platodb-without-jit "$P" | sed "s|$T/||"

if [ -n "$BROWSERS" ] && command -v node >/dev/null 2>&1; then
  echo "== the suite in browsers: $BROWSERS"
  (cd "$C" && cargo build -q --locked --target wasm32-unknown-unknown \
    --profile web -p platodb-web --features "suite jit")
  mkdir -p "$HERE/web/pkg"
  cp "$C/target/wasm32-unknown-unknown/web/platodb_web.wasm" \
    "$HERE/web/pkg/platodb-suite-jit.wasm"
  wc -c < "$HERE/web/pkg/platodb-suite-jit.wasm" | tr -d ' ' |
    sed 's/$/ bytes: platodb-suite-jit.wasm/'
  (cd "$HERE/../ch20-browser" && [ -d node_modules ] ||
    npm ci --no-audit --no-fund)
  WORK="$WORK" node "$HERE/test/suite.mjs"
  for b in $BROWSERS; do
    for m in jit off; do
      cmp suite-jit.txt "suite-$m-$b.txt" &&
        echo "$b, $m: the native transcript's bytes"
    done
  done
else
  echo "BROWSERS is not set: the browser runs are skipped (README.md)"
fi
