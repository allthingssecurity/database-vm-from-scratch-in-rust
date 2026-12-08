#!/bin/sh
# Chapter 22's timings, for the Linux lab VM (n2, the database on the
# Local SSD): pgbench's TPC-B-like script against `platodb serve` and
# against PostgreSQL 19 on the same disk, then one client with no server
# (tpcb.py) in the platodb shell and in SQLite. Not for a laptop: the
# numbers mean something only on the machine the chapter names.
#
# PGDATA_PORT is the port of a PostgreSQL 19 cluster whose data folder is
# on the Local SSD (default settings: synchronous_commit on, fsync on);
# PGBENCH and PSQL name its pgbench and psql; WORK a folder on the Local
# SSD; SQLITE3 the sqlite3 shell; SECONDS_EACH the length of each run (60).
set -e
HERE=$(cd "$(dirname "$0")" && pwd)
cd "$HERE/../platodb"
cargo build -q --locked --release -p platodb-cli
P="$PWD/target/release/platodb"
PSQL=${PSQL:-psql}
PGBENCH=${PGBENCH:-pgbench}
PYTHON=${PYTHON:-python3}
SQLITE3=${SQLITE3:-sqlite3}
PGDATA_PORT=${PGDATA_PORT:-5432}
SECONDS_EACH=${SECONDS_EACH:-60}
WORK=${WORK:-$HERE/work-timing}
rm -rf "$WORK"
mkdir -p "$WORK"
cd "$WORK"
uname -sr
nproc
"$PGBENCH" --version
"$PSQL" -X -A -t -h 127.0.0.1 -p "$PGDATA_PORT" -U postgres -d postgres \
  -c 'SHOW server_version' -c 'SHOW synchronous_commit' -c 'SHOW fsync'
"$SQLITE3" --version | cut -d' ' -f1
df -h . | tail -1

"$P" serve bench.db --listen 127.0.0.1:5433 > serve.out 2> serve.err &
SERVER=$!
trap 'kill $SERVER 2>/dev/null || true' EXIT
sleep 1
run() { # name port
  name=$1 port=$2
  "$PGBENCH" -h 127.0.0.1 -p "$port" -U postgres -i -I dtGp postgres \
    > "init-$name.txt" 2>&1
  for c in 1 4 16; do
    rm -f pgbench_log.*
    "$PGBENCH" -h 127.0.0.1 -p "$port" -U postgres -n -M prepared \
      -c $c -j $c -T "$SECONDS_EACH" -l postgres > "$name-c$c.txt" 2>&1
    tps=$(grep '^tps' "$name-c$c.txt" | cut -d' ' -f3)
    failed=$(grep '^number of failed' "$name-c$c.txt" | cut -d: -f2)
    echo "$name, $c clients: tps $tps; failed$failed; " \
      "$("$PYTHON" "$HERE/latency.py" pgbench_log.*)"
  done
}
echo "== pgbench -M prepared, TPC-B-like, scale 1, ${SECONDS_EACH} s each"
run platodb 5433
run postgresql "$PGDATA_PORT"
kill $SERVER
wait $SERVER 2>/dev/null || true
"$P" check bench.db | tail -1

echo "== one client, no server: 10,000 transactions of tpcb.py"
"$PYTHON" "$HERE/tpcb.py" init 1 > init.sql
"$PYTHON" "$HERE/tpcb.py" run 10000 22 > run.sql
"$P" shell --mode list one.db < init.sql > /dev/null
{ echo 'PRAGMA journal_mode=WAL;'; echo 'PRAGMA synchronous=FULL;'; cat init.sql; } |
  "$SQLITE3" one-sqlite.db > /dev/null
t0=$(date +%s.%N)
"$P" shell --mode list one.db < run.sql > one-platodb.txt
t1=$(date +%s.%N)
{ echo 'PRAGMA synchronous=FULL;'; cat run.sql; } |
  "$SQLITE3" one-sqlite.db > one-sqlite.txt
t2=$(date +%s.%N)
grep -v -x -e BEGIN -e COMMIT one-platodb.txt | cmp - one-sqlite.txt &&
  echo "the same balances read"
echo "platodb shell: $(echo "$t1 - $t0" | bc) s; sqlite3 (WAL, synchronous=FULL): $(echo "$t2 - $t1" | bc) s"
