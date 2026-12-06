#!/bin/sh
# Chapter 10 on your own machine: the conformance suite on the native
# build, then as wasm32-wasip2 under wasmtime, and, on an Apple silicon
# Mac with Rosetta 2 and the x86_64-apple-darwin target, as x86-64 code.
# Every build must pass every case, and their transcripts (everything
# the cases produced, the bytes of the files they wrote included) must
# be identical. Then what lies below the spec and differs: the NaN the
# CPU makes and the platform's maths library. Then the host: the clock
# and random numbers, free and fixed. SQLITE3 may name a sqlite3 shell
# for the same rules in SQLite (sqlite.sql). WORK names the folder for
# the files (default: work/ here).
set -e
HERE=$(cd "$(dirname "$0")" && pwd)
cd "$HERE/../platodb"
C="$PWD"
cargo build -q --locked --release -p platodb-cli -p platodb-conformance
T="$C/target/release"
WORK=${WORK:-$HERE/work}
rm -rf "$WORK"
mkdir -p "$WORK"

echo "== the suite, native build"
"$T/platodb-conformance" conformance --transcript "$WORK/native.txt" |
  tee "$WORK/report-native.txt"
"$T/platodb-conformance" --about
"$T/platodb-conformance" --libm "$WORK/libm-native.txt"

BUILDS=native
if command -v wasmtime >/dev/null 2>&1; then
  echo "== the suite, wasm32-wasip2 build under wasmtime"
  cargo build -q --locked --release --target wasm32-wasip2 \
    -p platodb-cli -p platodb-conformance
  W="$C/target/wasm32-wasip2/release"
  # The suite's folder is mapped to the same name inside the sandbox,
  # and the work folder to ".", where the transcript goes.
  (cd "$WORK" && wasmtime run --dir "$C/conformance::conformance" --dir . \
    "$W/platodb-conformance.wasm" conformance --transcript wasm.txt |
    tee report-wasm.txt)
  wasmtime run "$W/platodb-conformance.wasm" --about
  (cd "$WORK" && wasmtime run --dir . "$W/platodb-conformance.wasm" \
    --libm libm-wasm.txt)
  BUILDS="$BUILDS wasm"
else
  echo "wasmtime is not installed: skipped (chapter 2, section 2.3)"
fi

# x86-64 code on an arm64 Mac, translated by Rosetta 2: a third CPU on
# the same machine. Needs: rustup target add x86_64-apple-darwin.
if [ "$(uname -sm)" = "Darwin arm64" ] &&
  arch -x86_64 /usr/bin/true 2>/dev/null &&
  rustup target list --installed | grep -q x86_64-apple-darwin; then
  echo "== the suite, x86-64 build under Rosetta 2"
  cargo build -q --locked --release --target x86_64-apple-darwin \
    -p platodb-conformance
  X="$C/target/x86_64-apple-darwin/release/platodb-conformance"
  "$X" conformance --transcript "$WORK/x86.txt" | tee "$WORK/report-x86.txt"
  "$X" --about
  "$X" --libm "$WORK/libm-x86.txt"
  BUILDS="$BUILDS x86"
fi

echo "== compared with the native build"
for b in $BUILDS; do
  [ "$b" = native ] && continue
  cmp "$WORK/native.txt" "$WORK/$b.txt" &&
    echo "transcript: native and $b identical, $(wc -l < "$WORK/$b.txt" |
      tr -d ' ') lines, $(wc -c < "$WORK/$b.txt" | tr -d ' ') bytes"
  echo "report lines that differ (native, then $b):"
  diff "$WORK/report-native.txt" "$WORK/report-$b.txt" | grep '^[<>]' || true
  printf 'libm, native and %s: ' "$b"
  "$T/platodb-conformance" --libm-diff "$WORK/libm-native.txt" \
    "$WORK/libm-$b.txt"
done

echo "== the host: the system's clock and randomness, twice"
cd "$WORK"
cp "$HERE/mint.pasm" .
"$T/platodb" init host.db >/dev/null
"$T/platodb" run host.db mint.pasm
"$T/platodb" run host.db mint.pasm
echo "== a fixed host: PLATODB_NOW=ts:1796169600000000 PLATODB_SEED=10"
export PLATODB_NOW=ts:1796169600000000 PLATODB_SEED=10
"$T/platodb" run host.db mint.pasm | tee mint-native.txt
if [ -n "$W" ]; then
  wasmtime run --env PLATODB_NOW --env PLATODB_SEED --dir . \
    "$W/platodb.wasm" run host.db mint.pasm > mint-wasm.txt
  cmp mint-native.txt mint-wasm.txt &&
    echo "the wasm32-wasip2 build prints the same rows"
fi
unset PLATODB_NOW PLATODB_SEED

if [ -n "$SQLITE3" ]; then
  echo "== the same rules in SQLite"
  "$SQLITE3" :memory: < "$HERE/sqlite.sql" 2>&1
else
  echo "SQLITE3 is not set: the SQLite comparison is skipped (README.md)"
fi
