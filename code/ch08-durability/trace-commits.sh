#!/usr/bin/env bash
# Chapter 8, Linux only: where a commit's time goes on ext4. N one-row
# commits on platodb and on SQLite (WAL, synchronous=FULL), each traced
# with strace -T for its sync calls, with the ext4 journal commits
# counted from /proc/fs/jbd2 before and after. Run on the lab VM with
# WORK on the Local SSD: WORK=/mnt/ssd/ch08 ./trace-commits.sh
# P names a platodb binary (default: this snapshot, built here).
set -e
HERE=$(cd "$(dirname "$0")" && pwd)
N=${N:-2000}
if [ -z "$P" ]; then
  (cd "$HERE/../platodb" && cargo build -q --locked --release -p platodb-cli)
  P="$HERE/../platodb/target/release/platodb"
fi
SQ=${SQLITE3:-sqlite3}
WORK=${WORK:-$HERE/work}
mkdir -p "$WORK/trace"
cd "$WORK/trace"
DEV=$(basename "$(findmnt -no SOURCE --target .)")
JBD=$(ls -d /proc/fs/jbd2/"$DEV"-*)/info
journal() { awk 'NR == 1 { print $1 }' "$JBD"; }
# Sync calls in an strace -T log: count, then the median time of the
# first and the second half (microseconds).
summary() {
  for call in fdatasync fsync; do
    grep -E "^[0-9]+ +$call\(" "$1" | sed 's/.*<\([0-9.]*\)>$/\1/' > t.$call
    n=$(wc -l < t.$call)
    [ "$n" -gt 0 ] || continue
    half=$((n / 2))
    first=$(head -n "$half" t.$call | sort -n | awk '{a[NR]=$1} END {printf "%.0f", a[int((NR+1)/2)]*1e6}')
    second=$(tail -n +"$((half + 1))" t.$call | sort -n | awk '{a[NR]=$1} END {printf "%.0f", a[int((NR+1)/2)]*1e6}')
    echo "  $call: $n calls; median $first us in the first half, $second us in the second"
  done
}
"$SQ" :memory: "SELECT 'sqlite ' || sqlite_version()"
echo "file system: $(findmnt -no FSTYPE,OPTIONS --target .) on $DEV"

echo "== platodb ($("$P" --version)): $N commits, sync mode ${PLATODB_SYNC:-full}"
rm -f p.db p.db-wal
"$P" init p.db >/dev/null
j0=$(journal)
strace -f -T -e trace=fdatasync,fsync -o p.trace "$P" debug commits p.db "$N"
j1=$(journal)
echo "  ext4 journal commits: $((j1 - j0))"
summary p.trace

echo "== SQLite WAL, synchronous=FULL: $N commits"
"$P" debug sessions "$N" | grep -v -e '^BEGIN;$' -e '^COMMIT;$' > one.sql
rm -f s.db s.db-wal s.db-shm
"$SQ" s.db "PRAGMA journal_mode=WAL; CREATE TABLE sessions(token TEXT
  PRIMARY KEY, user INTEGER, expires INTEGER) WITHOUT ROWID;" >/dev/null
j0=$(journal)
{ printf 'PRAGMA synchronous=FULL;\n'; cat one.sql; } > full.sql
strace -f -T -e trace=fdatasync,fsync -o s.trace "$SQ" s.db < full.sql >/dev/null
j1=$(journal)
echo "  ext4 journal commits: $((j1 - j0))"
summary s.trace
echo "  rows: $("$SQ" s.db 'SELECT count(*) FROM sessions')"
