#!/bin/sh
# Chapter 7: transactions, snapshots and locks. The Hermitage isolation
# tests as separate processes (and the same steps on SQLite if SQLITE3
# names a sqlite3 shell); a writer holding the writer lock while another
# process gives up at once or waits; on Linux, the byte-range locks a
# reader holds, as /proc/locks lists them. WORK names the folder for the
# files (default: work/ here).
set -e
HERE=$(cd "$(dirname "$0")" && pwd)
cd "$HERE/../platodb"
cargo build -q --locked --release -p platodb-cli
P="$PWD/target/release/platodb"
WORK=${WORK:-$HERE/work}
rm -rf "$WORK"
mkdir -p "$WORK"
cd "$WORK"

echo "== Hermitage: two or three processes per test"
if [ -n "$SQLITE3" ]; then
  "$SQLITE3" :memory: "SELECT 'sqlite ' || sqlite_version()"
  "$P" debug hermitage hermitage sqlite="$SQLITE3"
else
  "$P" debug hermitage hermitage
fi

echo "== busy: one process holds the writer lock for a second"
"$P" init busy.db >/dev/null
{ echo "begin write"; echo "put 1 1"; sleep 1; echo "commit"; } |
  "$P" session busy.db > holder.log &
sleep 0.3
echo "-- busy timeout 0 (the default): gives up at once"
echo "put 2 2" | "$P" session busy.db
echo "-- busy timeout 5000 ms: waits for the lock"
echo "put 2 2" | PLATODB_TRACE=txn "$P" session busy.db busy=5000
wait
echo "-- the holder:"
cat holder.log
echo "scan" | "$P" session busy.db

if [ -r /proc/locks ]; then
  echo "== the locks of a reader and a writer (Linux: /proc/locks)"
  { echo "begin"; echo "get 1"; sleep 1; echo "commit"; } |
    "$P" session busy.db >/dev/null &
  { echo "begin write"; sleep 1; echo "commit"; } |
    "$P" session busy.db >/dev/null &
  sleep 0.5
  ino=$(stat -c %i busy.db)
  grep ":$ino " /proc/locks | sed 's/^[0-9]*: //' | sort -k6n
  wait
fi
