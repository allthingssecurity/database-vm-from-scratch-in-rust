#!/bin/sh
# Chapter 11 on your own machine. The verifier's verdicts on this
# chapter's programs and the book's earlier ones; the hostile programs
# run without it (PLATODB_VERIFY=off), to see what it saves us from;
# fuel stopping a program that never ends; the checks a verified run no
# longer makes; stored programs, and one planted behind platodb's back.
# All of it runs on the native build and, with wasmtime on the PATH, on
# the wasm32-wasip2 build, and the two outputs must be identical. Then
# the conformance suite, and the verifier on 10,000 damaged and 10,000
# random programs, on both builds, compared verdict by verdict.
# WORK names the folder for the files (default: work/ here).
set -e
HERE=$(cd "$(dirname "$0")" && pwd)
cd "$HERE/../platodb"
C="$PWD"
cargo build -q --locked --release -p platodb-cli -p platodb-conformance
T="$C/target/release"
WORK=${WORK:-$HERE/work}
rm -rf "$WORK"
mkdir -p "$WORK/native" "$WORK/wasm"
for d in native wasm; do
  cp "$HERE"/*.pasm "$C"/../ch09-bytecode/*.pasm "$WORK/$d"
done
SESSION="'QaZ_4Y7kvR2OljSc6BiXEs'"
DEC05=ts:1796428800000000

# The same commands for both builds; errors (stderr) are part of the
# story, so they go to the output too.
story() {
  echo "-- the verifier's verdicts"
  "$@" verify peek.pasm sneak.pasm spin.pasm grow.pasm count.pasm \
    orders.pasm del.pasm scan.pasm insert.pasm rotate.pasm add.pasm 2>&1 ||
    true
  "$@" init social.db 2>&1
  "$@" debug load social.db 10000 2>&1 | head -1
  echo "-- the hostile programs, without the verifier"
  export PLATODB_VERIFY=off
  "$@" run social.db peek.pasm "$SESSION" false 2>&1
  "$@" run social.db peek.pasm "$SESSION" true 2>&1 || true
  "$@" run social.db sneak.pasm $DEC05 2>&1 || true
  PLATODB_FUEL=1000000 "$@" run social.db spin.pasm "'nobody'" 2>&1 || true
  unset PLATODB_VERIFY
  echo "-- fuel: grow, verified, on ten orders"
  "$@" init orders.db 2>&1
  "$@" run orders.db orders.pasm 2>&1
  PLATODB_FUEL=100000 "$@" run orders.db grow.pasm 2>&1 || true
  "$@" kv scan orders.db 2>&1 | tail -2
  echo "-- a value read after its key was deleted"
  "$@" init d.db 2>&1
  "$@" run d.db del.pasm 2>&1
  echo "-- the checks of a run, unverified (off) and verified (on)"
  export PLATODB_TRACE=stats
  for v in off on; do
    PLATODB_VERIFY=$v "$@" run social.db scan.pasm "'Q'" "'R'" \
      ts:1796256000000000 2>&1 | tail -2
  done
  for v in off on; do
    PLATODB_VERIFY=$v "$@" run social.db insert.pasm \
      "'Qa-new-session-00000$v'" 42 ts:1796515200000000 2>&1 | tail -2
  done
  for v in off on; do
    PLATODB_VERIFY=$v "$@" run social.db rotate.pasm \
      "'Qa-new-session-00000$v'" "'Qa-new-session-00001$v'" 2>&1 | tail -2
  done
  unset PLATODB_TRACE
  echo "-- stored programs"
  "$@" store social.db scan.pasm count.pasm 2>&1
  "$@" call social.db count "'Q'" 2>&1
  "$@" debug plant social.db peek peek.pasm 2>&1
  "$@" programs social.db 2>&1
  "$@" call social.db peek "$SESSION" true 2>&1 || true
  "$@" check social.db 2>&1 | tail -1
}

echo "== native build"
(cd "$WORK/native" && story "$T/platodb") | tee "$WORK/story-native.txt"
if command -v wasmtime >/dev/null 2>&1; then
  echo "== wasm32-wasip2 build under wasmtime"
  cargo build -q --locked --release --target wasm32-wasip2 \
    -p platodb-cli -p platodb-conformance
  W="$C/target/wasm32-wasip2/release"
  wasm() {
    wasmtime run --env PLATODB_VERIFY --env PLATODB_FUEL \
      --env PLATODB_TRACE --dir . "$W/platodb.wasm" "$@"
  }
  (cd "$WORK/wasm" && story wasm) > "$WORK/story-wasm.txt"
  cmp "$WORK/story-native.txt" "$WORK/story-wasm.txt" &&
    echo "the wasm32-wasip2 build printed the same $(wc -l \
      < "$WORK/story-wasm.txt" | tr -d ' ') lines"
fi

echo "== the conformance suite"
"$T/platodb-conformance" "$C/conformance" --transcript "$WORK/suite-native.txt" |
  tail -2
echo "== the verifier on damaged and random programs"
cd "$C/../ch09-bytecode"
"$T/platodb-conformance" --verdicts "$WORK/verdicts-native.txt" \
  insert.pasm rotate.pasm scan.pasm
if [ -n "$W" ]; then
  echo "== the same two, wasm32-wasip2 build"
  cd "$C"
  wasmtime run --dir "$C/conformance::conformance" --dir "$WORK::work" \
    "$W/platodb-conformance.wasm" conformance \
    --transcript work/suite-wasm.txt | tail -2
  cd "$C/../ch09-bytecode"
  wasmtime run --dir . --dir "$WORK::work" "$W/platodb-conformance.wasm" \
    --verdicts work/verdicts-wasm.txt insert.pasm rotate.pasm scan.pasm |
    tail -1
  for f in suite verdicts; do
    cmp "$WORK/$f-native.txt" "$WORK/$f-wasm.txt" &&
      echo "$f: native and wasm identical, $(wc -l < "$WORK/$f-wasm.txt" |
        tr -d ' ') lines"
  done
fi
