#!/usr/bin/env bash
# Chapter 8: what a durable commit costs in each sync mode. N one-row
# commits (the social app's sessions), 5 runs per mode, a new database
# for each run; then SQLite 3.54.1 in WAL mode with synchronous=FULL on
# the same rows (on macOS with fullfsync ON and OFF). Prints each run and
# a summary line per mode: median and spread (min to max) of commits a
# second, and the median of the runs' median time per commit. Timings
# belong to the machine they ran on. SQLITE3 names a sqlite3 shell;
# WORK the folder for the files (default: work/ here).
set -e
HERE=$(cd "$(dirname "$0")" && pwd)
N=${N:-2000}
RUNS=${RUNS:-5}
cd "$HERE/../platodb"
cargo build -q --locked --release -p platodb-cli
P="$PWD/target/release/platodb"
WORK=${WORK:-$HERE/work}
mkdir -p "$WORK/bench"
cd "$WORK/bench"
SQ=${SQLITE3:-sqlite3}
case $(uname) in
  Darwin) MODES=${MODES:-full barrier fsync off}; FULLFSYNC="ON OFF" ;;
  *) MODES=${MODES:-full fsync off}; FULLFSYNC="OFF" ;;
esac
"$SQ" :memory: "SELECT 'sqlite ' || sqlite_version()"
: > summary.txt
for mode in $MODES; do
  echo "== platodb, sync mode $mode: $N commits, $RUNS runs"
  : > runs.txt
  for run in $(seq "$RUNS"); do
    rm -f p.db p.db-wal
    "$P" init p.db >/dev/null
    PLATODB_SYNC=$mode "$P" debug commits p.db "$N" | tee out.txt
    r=$(sed -n 's/.*s: \([0-9]*\) commits\/s.*/\1/p' out.txt)
    m=$(sed -n 's/^per commit: median \([0-9]*\) us.*/\1/p' out.txt)
    echo "$r $m" >> runs.txt
  done
  sort -n runs.txt | awk -v what="platodb $mode" '{ r[NR] = $1; m[NR] = $2 }
    END { mid = int((NR + 1) / 2)
      printf "%-30s %6d commits/s (%d to %d)\n", what, r[mid], r[1], r[NR] }' \
    >> summary.txt
  sort -n -k2 runs.txt | awk -v what="  per commit, median of medians" \
    '{ m[NR] = $2 } END { printf "%-30s %6d us\n", what, m[int((NR + 1) / 2)] }' \
    >> summary.txt
done
"$P" debug sessions "$N" | grep -v -e '^BEGIN;$' -e '^COMMIT;$' > one.sql
TIMEFORMAT=%3R
for ff in $FULLFSYNC; do
  echo "== SQLite WAL, synchronous=FULL, fullfsync=$ff: $N commits, $RUNS runs"
  : > runs.txt
  for run in $(seq "$RUNS"); do
    rm -f s.db s.db-wal s.db-shm
    "$SQ" s.db "PRAGMA journal_mode=WAL; CREATE TABLE sessions(token TEXT
      PRIMARY KEY, user INTEGER, expires INTEGER) WITHOUT ROWID;" >/dev/null
    t=$( { time { printf 'PRAGMA synchronous=FULL;\nPRAGMA fullfsync=%s;\n' "$ff"
                  cat one.sql; } | "$SQ" s.db >/dev/null; } 2>&1 )
    awk -v n="$N" -v t="$t" 'BEGIN {
      printf "%d commits in %.3f s: %.0f commits/s, %.0f us each\n",
        n, t, n / t, t * 1e6 / n }'
    awk -v n="$N" -v t="$t" 'BEGIN { printf "%d %d\n", n / t, t * 1e6 / n }' \
      >> runs.txt
  done
  sort -n runs.txt | awk -v what="sqlite fullfsync=$ff" '{ r[NR] = $1 }
    END { mid = int((NR + 1) / 2)
      printf "%-30s %6d commits/s (%d to %d)\n", what, r[mid], r[1], r[NR] }' \
    >> summary.txt
done
echo "== summary"
cat summary.txt
