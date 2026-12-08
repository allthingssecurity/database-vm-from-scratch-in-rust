#!/bin/sh
# Chapter 20 on your own machine: platodb in Chromium, Firefox and WebKit,
# headless, driven by Playwright (install it once: README.md).
#
# Natively: the social example writes social.db (10,000 users); the
# command line asks queries.sql and a key-value scan, then, in two more
# runs, writes writes.sql and chapter 18's sign-up (signup.txt) as one
# transaction, and checks the file. The conformance suite runs natively.
# Then in each browser: the suite (test/suite.mjs); social.db imported,
# the same questions and the same writes, the file exported and given
# back to the command line (test/roundtrip.mjs); two tabs on one file
# (test/tabs.mjs); the browser killed while it commits, KILLS times on
# OPFS and IDB_KILLS times on the IndexedDB fallback (test/crash.mjs);
# the app offline (test/offline.mjs); a Firefox private window
# (test/private.mjs). Every answer is compared with the native one.
# BROWSERS picks browsers (default: all three); WORK the folder for the
# files (default: work/ here).
set -e
HERE=$(cd "$(dirname "$0")" && pwd)
cd "$HERE/../platodb"
C="$PWD"
cargo build -q --locked --release -p platodb-cli -p platodb-conformance
cargo build -q --locked --release -p platodb --example social
# The two modules the pages load: platodb.wasm, and platodb-suite.wasm
# with the conformance suite.
mkdir -p "$HERE/web/pkg"
for f in "" suite; do
  cargo build -q --locked --target wasm32-unknown-unknown --profile web \
    -p platodb-web ${f:+--features $f}
  cp target/wasm32-unknown-unknown/web/platodb_web.wasm \
    "$HERE/web/pkg/platodb${f:+-$f}.wasm"
done
T="$C/target/release"
WORK=${WORK:-$HERE/work}
export WORK
rm -rf "$WORK"
mkdir -p "$WORK/native"
cd "$HERE"
[ -d node_modules ] || npm ci --no-audit --no-fund

echo "== the modules"
wc -c web/pkg/platodb.wasm web/pkg/platodb-suite.wasm

echo "== native: social.db, the questions, the writes"
cd "$WORK/native"
"$T/examples/social" social.db 10000 2>&1 | tail -1
cp social.db written.db
"$T/platodb" sql written.db < "$HERE/queries.sql" > queries.txt 2>&1
"$T/platodb" kv scan written.db sessions limit 3 > scan.txt 2>&1
"$T/platodb" sql written.db < "$HERE/writes.sql" > writes.txt 2>&1
grep -v '^--' "$HERE/signup.txt" > builder.txt
"$T/platodb" txn written.db < builder.txt > txn.txt 2>&1
"$T/platodb" check written.db > check.txt 2>&1
cat queries.txt scan.txt writes.txt txn.txt
tail -1 check.txt
cd "$C"
"$T/platodb-conformance" conformance --transcript "$WORK/suite-native.txt" |
  tail -2
cd "$HERE"

echo "== the suite in the browsers"
node test/suite.mjs
for f in "$WORK"/suite-*.txt; do
  [ "$f" = "$WORK/suite-native.txt" ] && continue
  cmp "$WORK/suite-native.txt" "$f" &&
    echo "$(basename "$f" .txt): the native build's transcript, byte for byte"
done

echo "== one file, both ways"
node test/roundtrip.mjs
cd "$WORK"
for d in chromium firefox webkit; do
  [ -d "$d" ] || continue
  for f in queries scan writes txn builder; do
    cmp -s "native/$f.txt" "$d/$f.txt" ||
      { echo "$d: $f.txt differs from the native one"; exit 1; }
  done
  echo "$d: queries, scan, writes, transaction and builder lines as native"
  tail -1 "$d/check.txt"
  "$T/platodb" check "$d/social.db" | tail -1
  "$T/platodb" sql "$d/social.db" < "$HERE/queries.sql" > "$d/native-queries.txt" 2>&1
  cp native/written.db again.db
  "$T/platodb" sql again.db < "$HERE/queries.sql" > again.txt 2>&1
  cmp -s again.txt "$d/native-queries.txt" &&
    echo "$d: its export asked natively gives the native answers"
done
if command -v sha256sum >/dev/null; then S=sha256sum; else S="shasum -a 256"; fi
$S native/written.db */social.db | grep -v native/social.db
cd "$HERE"

echo "== two tabs"
node test/tabs.mjs
echo "== the browser killed while it commits"
KILLS=${KILLS:-20} node test/crash.mjs
echo "== the same on the IndexedDB fallback"
STORE=idb KILLS=${IDB_KILLS:-5} node test/crash.mjs
echo "== offline"
node test/offline.mjs
echo "== a private window"
node test/private.mjs
