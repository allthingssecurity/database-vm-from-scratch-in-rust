#!/bin/sh
# Chapter 22 on your own machine: platodb as a PostgreSQL server.
#
# The social example writes social.db (10,000 users); `platodb serve`
# serves it on 127.0.0.1. psql asks questions.sql through the server
# and the shell asks it of the file: the answers must be the same bytes.
# psql's \dt and \d users read the catalog. A driver (psycopg 3,
# python/prepared.py) prepares a statement on the server, reads binary
# results and commits a transaction; python/isolation.py interleaves
# two sessions: snapshot isolation, a write conflict (40001), and the
# one writer. Then pgbench: -i -I dtGp (its tables, made by the server)
# and runs of the TPC-B-like script in its three query modes, each
# checked: the four sums of balances must agree; then 1,000 one-INSERT
# transactions from 8 clients (insert.sql), where group commit lets one
# sync serve several commits. Last, the crash test:
# the server is killed (SIGKILL) while pgbench runs, three times; every
# transaction pgbench logged as done must be in the file, the sums must
# still agree, and the file must check clean and open in the shell.
#
# With SQLITE3 set (the sqlite3 shell), one client with no server: the
# same 200 TPC-B-like transactions (tpcb.py) in SQLite and in the
# platodb shell, which must read the same balances and end with the
# same sums.
#
# PSQL and PGBENCH name PostgreSQL 19's psql and pgbench (on the PATH);
# PYTHON a Python 3 with psycopg 3 (`pip install "psycopg[binary]"`);
# PORT the server's port (5433); WORK the folder for the files (work/).
# No timings are printed: the counts and the checks are the result.
set -e
HERE=$(cd "$(dirname "$0")" && pwd)
# PYTHON=venv/bin/python names a file from where run.sh was started.
case ${PYTHON:-} in /* | '') ;; */*) PYTHON=$PWD/$PYTHON ;; esac
cd "$HERE/../platodb"
C="$PWD"
cargo build -q --locked --release -p platodb-cli
cargo build -q --locked --release -p platodb --example social
T="$C/target/release"
P="$T/platodb"
PSQL=${PSQL:-psql}
PGBENCH=${PGBENCH:-pgbench}
PYTHON=${PYTHON:-python3}
PORT=${PORT:-5433}
WORK=${WORK:-$HERE/work}
rm -rf "$WORK"
mkdir -p "$WORK"
cd "$WORK"
PGHOST=127.0.0.1 PGPORT=$PORT PGUSER=reader PGDATABASE=social
export PGHOST PGPORT PGUSER PGDATABASE
DSN="host=127.0.0.1 port=$PORT user=reader dbname=social"
SERVER=
start() {
  "$P" serve social.db --listen "127.0.0.1:$PORT" >> serve.out 2>> serve.err &
  SERVER=$!
  i=0
  until "$PSQL" -X -q -c '' 2>/dev/null; do
    i=$((i + 1))
    [ $i -lt 100 ] || { echo "the server did not start"; cat serve.err; exit 1; }
    sleep 0.1
  done
}
stop() { kill "$SERVER"; wait "$SERVER" 2>/dev/null || true; SERVER=; }
trap 'if [ -n "$SERVER" ]; then kill "$SERVER" 2>/dev/null; fi' EXIT
"$PSQL" --version
"$PGBENCH" --version
"$PYTHON" -c 'import psycopg; print("psycopg", psycopg.__version__)'

echo "== social.db, served"
"$T/examples/social" social.db 10000 2>&1 | tail -1
PLATODB_TRACE=wire
export PLATODB_TRACE
start
unset PLATODB_TRACE
head -1 serve.out

echo "== questions.sql: psql through the server, the shell on the file"
"$PSQL" -X -A -t -f "$HERE/questions.sql" > psql.txt
"$P" shell --mode list social.db < "$HERE/questions.sql" > shell.txt
cat psql.txt
cmp psql.txt shell.txt && echo "psql and the shell: the same bytes"
echo "-- what the server read and sent for the second question"
grep -A1 'Query "SELECT id, name, city FROM users WHERE id = 4242' serve.err |
  sed 's/^s[0-9]*/s/'

echo "== psql's \\dt and \\d users"
"$PSQL" -X -c '\dt' -c '\d users'

echo "== a driver: psycopg, a prepared statement"
: > serve.err
"$PYTHON" "$HERE/python/prepared.py" "$DSN"
echo "-- the messages psycopg sent"
sed 's/^s[0-9]*/s/' serve.err | grep -v -e '^s: ' -e Terminate

echo "== two sessions"
"$PYTHON" "$HERE/python/isolation.py" "$DSN"
stop

echo "== pgbench -i -I dtGp"
PLATODB_TRACE=sessions
export PLATODB_TRACE
start
unset PLATODB_TRACE
"$PGBENCH" -i -I dtGp 2>&1 | grep -v '^done in'
sums() {
  "$PSQL" -X -A -t -F ' ' \
    -c 'SELECT count(*), sum(abalance) FROM pgbench_accounts' \
    -c 'SELECT count(*), sum(tbalance) FROM pgbench_tellers' \
    -c 'SELECT count(*), sum(bbalance) FROM pgbench_branches' \
    -c 'SELECT count(*), sum(delta) FROM pgbench_history' |
    awk 'BEGIN { split("accounts tellers branches history", t, " ") }
         { printf "%s%s %s rows, sum %s", (NR > 1 ? "; " : ""), t[NR], $1,
           ($2 == "" ? "NULL" : $2) } END { print "" }'
}
same() {
  "$PSQL" -X -A -t -c 'SELECT sum(abalance) FROM pgbench_accounts' \
    -c 'SELECT sum(tbalance) FROM pgbench_tellers' \
    -c 'SELECT sum(bbalance) FROM pgbench_branches' \
    -c 'SELECT sum(delta) FROM pgbench_history' | sort -u | wc -l | tr -d ' '
}
sums
# The sessions' WAL counts, once every session has closed.
walcounts() {
  i=0
  while [ "$(grep -c ': closed;' serve.err)" -lt "$(grep -c ': user ' serve.err)" ]
  do
    i=$((i + 1))
    [ $i -lt 100 ] || break
    sleep 0.1
  done
  awk '/closed; its WAL/ {
         sub(/.*its WAL: /, ""); split($0, f, ", ")
         c += f[1]; o += f[2]; s += f[3] }
       END { print c " commits (" o " made durable by another session'"'"'s" \
             " sync), " s " syncs of the WAL" }' serve.err
}
for mode in simple extended prepared; do
  echo "== pgbench -n -M $mode -c 4 -t 250"
  : > serve.err
  "$PGBENCH" -n -M $mode -c 4 -t 250 > bench-$mode.txt 2>&1
  grep -E '^(query mode|number of clients|number of transactions|number of failed)' \
    bench-$mode.txt
  echo "the sessions' WALs: $(walcounts)"
  sums
  echo "distinct sums of balances and deltas: $(same)"
done
echo "== one statement per transaction: pgbench -n -c 8 -t 125 -f insert.sql"
"$PSQL" -X -q -c 'CREATE TABLE hits (client int, v int)'
: > serve.err
"$PGBENCH" -n -c 8 -t 125 -f "$HERE/insert.sql" > bench-insert.txt 2>&1
grep -E '^(number of clients|number of transactions actually|number of failed)' \
  bench-insert.txt
echo "the sessions' WALs: $(walcounts)"
"$PSQL" -X -A -t -F ' ' -c 'SELECT count(*), min(client), max(client) FROM hits' |
  awk '{ print "hits: " $1 " rows, clients " $2 " to " $3 }'
stop
"$P" check social.db | tail -1

echo "== the crash test: SIGKILL while pgbench runs"
before=$("$P" sql social.db 'SELECT count(*) FROM pgbench_history' |
  sed -n 2p | tr -d '()')
logged=0
for round in 1 2 3; do
  start
  rm -f pgbench_log.*
  "$PGBENCH" -n -c 4 -T 60 -l > crash-$round.txt 2>&1 &
  BENCH=$!
  sleep 2
  kill -KILL "$SERVER"
  wait "$SERVER" 2>/dev/null || true
  SERVER=
  wait "$BENCH" || true
  done_here=$(cat pgbench_log.* | wc -l | tr -d ' ')
  logged=$((logged + done_here))
  aborted=$(grep -c 'client .* aborted' crash-$round.txt || true)
  echo "round $round: server killed; pgbench logged $done_here transactions" \
    "as done, $aborted clients aborted"
done
"$P" check social.db | tail -1
after=$("$P" sql social.db 'SELECT count(*) FROM pgbench_history' |
  sed -n 2p | tr -d '()')
echo "history rows: $before before, $after after: $((after - before)) new;" \
  "pgbench logged $logged as done"
[ $((after - before)) -ge "$logged" ] &&
  echo "every transaction pgbench was told had committed is in the file"
start
sums
echo "distinct sums of balances and deltas: $(same)"
stop
echo "== the same file in the shell"
"$P" shell --mode list social.db <<'SQL'
SELECT count(*) FROM pgbench_history;
SELECT tid, bid, aid, delta FROM pgbench_history ORDER BY rowid DESC LIMIT 1;
SELECT id, name, city FROM users WHERE id = 4242;
SQL

if [ -n "$SQLITE3" ]; then
  echo "== one client, no server: tpcb.py in $("$SQLITE3" --version |
    cut -d' ' -f1) and in the platodb shell"
  "$PYTHON" "$HERE/tpcb.py" init 1 > tpcb-init.sql
  "$PYTHON" "$HERE/tpcb.py" run 200 22 > tpcb-run.sql
  "$P" shell --mode list tpcb.db < tpcb-init.sql > /dev/null
  "$P" shell --mode list tpcb.db < tpcb-run.sql |
    grep -v -x -e BEGIN -e COMMIT > tpcb-platodb.txt
  { echo 'PRAGMA journal_mode=WAL;'; cat tpcb-init.sql; } |
    "$SQLITE3" tpcb-sqlite.db > /dev/null
  "$SQLITE3" tpcb-sqlite.db < tpcb-run.sql > tpcb-sqlite.txt
  cmp tpcb-platodb.txt tpcb-sqlite.txt &&
    echo "the same $(wc -l < tpcb-sqlite.txt | tr -d ' ') balances read"
  Q='SELECT sum(abalance) FROM pgbench_accounts;
SELECT sum(tbalance) FROM pgbench_tellers;
SELECT sum(bbalance) FROM pgbench_branches;
SELECT count(*), sum(delta) FROM pgbench_history;'
  echo "platodb: $(echo "$Q" | "$P" shell --mode list tpcb.db | tr '\n' ' ')"
  echo "SQLite:  $(echo "$Q" | "$SQLITE3" tpcb-sqlite.db | tr '\n' ' ')"
fi
