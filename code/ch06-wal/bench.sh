#!/usr/bin/env bash
# Chapter 6: commits per second on this machine, platodb against SQLite.
# N transactions of one row each (the social app's sessions, the same
# rows on both sides), 5 runs each, a new database for every run. Both
# durable at every commit: platodb syncs its WAL through Vfs::sync (Rust's
# File::sync_data, which is F_FULLFSYNC on macOS); SQLite in WAL mode
# with synchronous=FULL and fullfsync=ON. Chapter 8 explains the sync
# calls and what they cost on each OS. Needs $SQLITE3 or sqlite3. WORK
# names the folder for the files (default: work/ here).
set -e
HERE=$(cd "$(dirname "$0")" && pwd)
N=${N:-2000}
cd "$HERE/../platodb"
cargo build -q --locked --release -p platodb-cli
P="$PWD/target/release/platodb"
WORK=${WORK:-$HERE/work}
mkdir -p "$WORK/bench"
cd "$WORK/bench"
SQ=${SQLITE3:-sqlite3}
"$SQ" :memory: "SELECT 'sqlite ' || sqlite_version()"
TIMEFORMAT=%3R
echo "== platodb: $N commits, 5 runs"
for run in 1 2 3 4 5; do
  rm -f p.db p.db-wal
  "$P" init p.db >/dev/null
  "$P" debug commits p.db "$N"
done
echo "== SQLite WAL, synchronous=FULL, fullfsync=ON: $N commits, 5 runs"
"$P" debug sessions "$N" | grep -v -e '^BEGIN;$' -e '^COMMIT;$' > one.sql
for run in 1 2 3 4 5; do
  rm -f s.db s.db-wal s.db-shm
  "$SQ" s.db "PRAGMA journal_mode=WAL; CREATE TABLE sessions(token TEXT
    PRIMARY KEY, user INTEGER, expires INTEGER) WITHOUT ROWID;" >/dev/null
  t=$( { time { printf 'PRAGMA synchronous=FULL;\nPRAGMA fullfsync=ON;\n'
                cat one.sql; } | "$SQ" s.db >/dev/null; } 2>&1 )
  rows=$("$SQ" s.db "SELECT count(*) FROM sessions")
  awk -v n="$N" -v t="$t" -v r="$rows" 'BEGIN {
    printf "%d commits in %.3f s: %.0f commits/s (%d rows)\n", n, t, n / t, r }'
done
