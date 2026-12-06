#!/bin/sh
# Chapter 9 on your own machine: the VM's tests with their counts, then
# the chapter's story on a file of 10,000 sessions: assemble, run, trace,
# write, a failed transaction, and disassemble-reassemble-compare. With
# wasmtime installed, the wasm32-wasip2 build tells the same story and
# its output must equal the native one byte for byte. SQLITE3 may name a
# sqlite3 shell for the same scan in SQLite. WORK names the folder for
# the files (default: work/ here).
set -e
HERE=$(cd "$(dirname "$0")" && pwd)
cd "$HERE/../platodb"
cargo build -q --locked --release -p platodb-cli
P="$PWD/target/release/platodb"
WORK=${WORK:-$HERE/work}
rm -rf "$WORK"
mkdir -p "$WORK"

# The VM's own tests, with the counts they print. CARGO_TARGET_*_RUNNER
# runs them under wasmtime for the wasm build; the code folder is mapped
# to the same path, as the tests read the .pasm files from there.
vm_tests() {
  echo "== round trips and damaged programs"
  cargo test -q --locked --release -p platodb-vm "$@" --test roundtrip -- \
    --nocapture --test-threads=1 2>&1 |
    grep -v -e '^$' -e '^running' -e '^test result' | sed 's/^\.*//' |
    grep -v '^$'
  echo "== conformance cases"
  cargo test -q --locked --release -p platodb-vm "$@" --test conformance \
    -- --nocapture 2>&1 | grep 'conformance files'
}
vm_tests | tee "$WORK/tests.txt"
cd "$WORK"
cp "$HERE"/*.pasm .

native() { "$P" "$@"; }

# The same commands for both builds; errors (stderr) are part of the
# story, so they go to the output too.
story() {
  "$@" init social.db 2>&1
  "$@" debug load social.db 10000 2>&1 | head -1
  for p in scan insert rotate add; do "$@" asm $p.pasm 2>&1; done
  echo "-- run scan: tokens from 'Qa' to 'Qb', expiring before 2026-12-05"
  "$@" run social.db scan.pbc "'Qa'" "'Qb'" ts:1796428800000000 2>&1
  echo "-- the same, traced (PLATODB_TRACE=vm)"
  PLATODB_TRACE=vm "$@" run social.db scan.pbc "'Qa'" "'Qb'" \
    ts:1796428800000000 2>&1
  echo "-- run scan: tokens from 'Q' to 'R', expiring before 2026-12-03"
  "$@" run social.db scan.pbc "'Q'" "'R'" ts:1796256000000000 2>&1
  echo "-- insert a session, then the same token again"
  "$@" run social.db insert.pbc "'Qa-new-session-000001'" 42 \
    ts:1796515200000000 2>&1
  "$@" run social.db insert.pbc "'Qa-new-session-000001'" 43 \
    ts:1796515200000000 2>&1 || true
  echo "-- rotate to a token that is taken: rolled back"
  "$@" run social.db rotate.pbc "'Qa-new-session-000001'" \
    "'QaZ_4Y7kvR2OljSc6BiXEs'" 2>&1 || true
  "$@" kv get social.db Qa-new-session-000001 2>&1
  echo "-- rotate to a free token"
  "$@" run social.db rotate.pbc "'Qa-new-session-000001'" \
    "'Qa-new-session-000002'" 2>&1
  "$@" kv scan social.db from=Qa to=Qb 2>&1
  "$@" check social.db 2>&1 | tail -1
  echo "-- disassemble, reassemble, compare"
  "$@" disasm scan.pbc > again.pasm
  "$@" asm again.pasm again.pbc 2>&1
  cmp scan.pbc again.pbc && echo "scan.pbc and again.pbc are identical"
  "$@" run social.db add.pbc 40 2 2>&1
}

echo "== the story, native build"
story native | tee native.txt
echo "== scan.pbc, byte by byte"
"$P" debug dump scan.pbc 0 100
echo "== add.pbc, byte by byte"
"$P" debug dump add.pbc 0 64
echo "== the disassembly of scan.pbc"
cat again.pasm

echo "== the same story, wasm32-wasip2 build under wasmtime"
if command -v wasmtime >/dev/null 2>&1; then
  cd "$HERE/../platodb"
  C=$(cd .. && pwd)
  CARGO_TARGET_WASM32_WASIP2_RUNNER="wasmtime run --dir $C::$C" \
    vm_tests --target wasm32-wasip2 > "$WORK/tests-wasm.txt"
  cmp "$WORK/tests.txt" "$WORK/tests-wasm.txt" &&
    echo "the VM's tests print the same counts under wasmtime"
  cargo build -q --locked --release -p platodb-cli --target wasm32-wasip2
  W="$PWD/target/wasm32-wasip2/release/platodb.wasm"
  mkdir -p "$WORK/wasm"
  cd "$WORK/wasm"
  cp "$HERE"/*.pasm .
  wasm() { wasmtime run --env PLATODB_TRACE --dir . "$W" "$@"; }
  # The wasm build says "wasm/" nowhere: paths are relative, as above.
  story wasm > wasm.txt
  cmp ../native.txt wasm.txt &&
    echo "native.txt and wasm.txt are identical: $(wc -l < wasm.txt |
      tr -d ' ') lines"
  cmp ../scan.pbc scan.pbc && echo "scan.pbc is the same bytes from both"
  cd "$WORK"
else
  echo "wasmtime is not installed: skipped (chapter 2, section 2.3)"
fi

if [ -n "$SQLITE3" ]; then
  echo "== the same scan in SQLite"
  "$SQLITE3" :memory: "SELECT 'sqlite ' || sqlite_version()"
  rm -f sq.db
  "$SQLITE3" sq.db "CREATE TABLE sessions(token TEXT PRIMARY KEY,
    user INTEGER, expires INTEGER) WITHOUT ROWID;"
  "$P" debug sessions 10000 | "$SQLITE3" sq.db
  "$SQLITE3" sq.db < "$HERE/scan.sql"
else
  echo "SQLITE3 is not set: the SQLite comparison is skipped (README.md)"
fi
