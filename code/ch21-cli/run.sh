#!/bin/sh
# Chapter 21 on your own machine: one database file, four doors.
#
# The social example writes social.db (10,000 users) and a copy,
# shared.db, which everything below uses. The shell (list mode), a C
# program through the C ABI (c/query.c, linked with libplatodb.a) and a
# Python script through the binding (python/query.py, which loads the
# shared library) ask questions.sql; their outputs must be the same
# bytes. Then C writes a post (c/post.c, bound parameters) and Python
# writes a sign-up in one transaction (python/signup.py), and the three
# doors ask later.sql. Then `platodb export` makes to-browser.db, which
# each browser imports (test/browser.mjs, with chapter 20's pages),
# asks the same questions of, changes and exports; every door asks the
# exported files again. Then the file format's versions (spec 4.13): a
# file from a future platodb is refused by every door, one that only a
# future platodb may write is read and not written. Last, the shell's
# .dump read back into a new file gives the same dump and answers.
#
# PYTHON names the Python 3 to use (python3); CC the C compiler (cc);
# BROWSERS the browsers (chromium, firefox, webkit; "none" skips them;
# the browsers come from chapter 20's install.sh). WORK is the folder
# for the files (work/ here).
set -e
HERE=$(cd "$(dirname "$0")" && pwd)
cd "$HERE/../platodb"
C="$PWD"
cargo build -q --locked --release -p platodb-cli
cargo build -q --locked --release -p platodb --example social
cargo rustc -q --locked --release -p platodb --features capi --lib \
  --crate-type cdylib,staticlib
T="$C/target/release"
PYTHON=${PYTHON:-python3}
CC=${CC:-cc}
WORK=${WORK:-$HERE/work}
export WORK
rm -rf "$WORK"
mkdir -p "$WORK/bin"
# What `cargo rustc ... -- --print native-static-libs` lists for each
# OS: the system libraries Rust's standard library needs, minus those
# the C compiler links anyway.
case $(uname -s) in
  Darwin) SYSLIBS="-liconv"; SHARED=libplatodb.dylib ;;
  *) SYSLIBS="-lgcc_s -lutil -lrt -lpthread -lm -ldl"; SHARED=libplatodb.so ;;
esac
for p in query post; do
  $CC -O2 -Wall -I "$C/platodb/include" "$HERE/c/$p.c" \
    "$T/libplatodb.a" $SYSLIBS -o "$WORK/bin/$p"
done
PLATODB_LIB="$T/$SHARED"
export PLATODB_LIB
P="$T/platodb"
Q="$WORK/bin/query"
PY="$HERE/python"
cd "$WORK"

echo "== the library"
ls -l "$T/libplatodb.a" "$T/$SHARED" | awk '{print $5, $NF}' |
  sed "s|$T/||"
echo "C ABI version $("$PYTHON" -c 'import sys
sys.path.insert(0, sys.argv[1])
import platodb
print(platodb._lib.pdb_abi_version(), platodb.version)' "$PY")"

echo "== social.db, and four doors on one copy"
"$T/examples/social" social.db 10000 2>&1 | tail -1
cp social.db shared.db
"$P" shell --mode list shared.db < "$HERE/questions.sql" > shell.txt
"$Q" shared.db < "$HERE/questions.sql" > c.txt
"$PYTHON" "$PY/query.py" shared.db < "$HERE/questions.sql" > python.txt
cat shell.txt
cmp shell.txt c.txt && cmp shell.txt python.txt &&
  echo "C and Python: the shell's answers, byte for byte"

echo "== a post from C, a sign-up from Python"
"$WORK/bin/post" shared.db 900002 "hello from C"
"$PYTHON" "$PY/signup.py" shared.db
"$P" shell --mode list shared.db < "$HERE/later.sql" > later-shell.txt
"$Q" shared.db < "$HERE/later.sql" > later-c.txt
"$PYTHON" "$PY/query.py" shared.db < "$HERE/later.sql" > later-python.txt
cat later-shell.txt
cmp later-shell.txt later-c.txt && cmp later-shell.txt later-python.txt &&
  echo "C and Python: the shell's answers, byte for byte"

echo "== the browser"
"$P" export shared.db to-browser.db
"$P" sql to-browser.db < "$HERE/questions.sql" > questions-rows.txt 2>&1
"$P" sql to-browser.db < "$HERE/later.sql" > later-rows.txt 2>&1
BROWSERS=${BROWSERS:-chromium firefox webkit}
if [ "$BROWSERS" != none ]; then
  cd "$C"
  cargo build -q --locked --target wasm32-unknown-unknown --profile web \
    -p platodb-web
  mkdir -p "$HERE/../ch20-browser/web/pkg"
  cp target/wasm32-unknown-unknown/web/platodb_web.wasm \
    "$HERE/../ch20-browser/web/pkg/platodb.wasm"
  cd "$HERE/../ch20-browser"
  [ -d node_modules ] || npm ci --no-audit --no-fund
  cd "$HERE"
  BROWSERS="$BROWSERS" node test/browser.mjs
  cd "$WORK"
  for b in $BROWSERS; do
    cmp questions-rows.txt "$b/questions.txt" &&
      cmp later-rows.txt "$b/later.txt" &&
      echo "$b: platodb sql's answers, byte for byte"
    "$P" check "$b/from-browser.db" | tail -1
    "$P" shell --mode list "$b/from-browser.db" < "$HERE/later.sql" \
      > "$b/later-shell.txt"
    "$Q" "$b/from-browser.db" < "$HERE/later.sql" > "$b/later-c.txt"
    "$PYTHON" "$PY/query.py" "$b/from-browser.db" < "$HERE/later.sql" \
      > "$b/later-python.txt"
    cmp "$b/later-shell.txt" "$b/later-c.txt" &&
      cmp "$b/later-shell.txt" "$b/later-python.txt" &&
      echo "$b: its file asked by the shell, C and Python: the same answers"
  done
  for b in $BROWSERS; do
    head -1 "$b/later-shell.txt"
    break
  done
  # The same write natively, on a copy of the file the browsers imported.
  cp to-browser.db moved.db
  "$P" sql moved.db "UPDATE users SET city = 'Porto' WHERE id = 100002"
  if command -v sha256sum >/dev/null; then S=sha256sum
  else S="shasum -a 256"; fi
  $S moved.db */from-browser.db
fi

echo "== format versions: a file from a future platodb"
cp social.db future.db
cp social.db readonly.db
"$P" debug version future.db 2 2
"$P" debug version readonly.db 1 2
echo "SELECT count(*) FROM users;" > count.sql
echo "UPDATE users SET city = 'Oslo' WHERE id = 1;" > move.sql
"$P" shell future.db < count.sql 2>&1 || true
"$Q" future.db < count.sql 2>&1 || true
"$PYTHON" "$PY/query.py" future.db < count.sql 2>&1 || true
"$P" import fresh.db future.db 2>&1 || true
[ -e fresh.db ] || echo "fresh.db: not made"
"$P" shell --mode list readonly.db < count.sql
"$P" shell readonly.db < move.sql 2>&1 || true
"$Q" readonly.db < move.sql 2>&1 || true

echo "== .dump, and the dump read back"
echo ".dump" | "$P" shell shared.db > dump.sql
"$P" shell restored.db < dump.sql > restore.txt
echo ".dump" | "$P" shell restored.db > dump2.sql
wc -l < dump.sql | tr -d ' ' | sed 's/$/ lines in dump.sql/'
grep -v -E '^(INSERT|\.kv batch)' dump.sql
tail -3 restore.txt
cmp dump.sql dump2.sql && echo "the restored file dumps the same script"
"$P" sql restored.db < "$HERE/questions.sql" > restored-rows.txt 2>&1
"$P" sql shared.db < "$HERE/questions.sql" > shared-rows.txt 2>&1
cmp shared-rows.txt restored-rows.txt && echo "and gives the same answers"
size() { wc -c < "$1" | tr -d ' '; }
cmp -s shared.db restored.db ||
  echo "different bytes: shared.db $(size shared.db)," \
    "restored.db $(size restored.db)"
"$P" check restored.db | tail -1
