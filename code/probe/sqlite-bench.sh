#!/bin/sh
# SQLite CLI baseline: WAL mode, 10,000 single-row transactions (one commit
# each) with synchronous=FULL and NORMAL, and 1,000,000 rows in one.
# Usage: sh sqlite-bench.sh DIR LABEL
D=${1:?}; L=${2:-dev}; mkdir -p $D
for sync in FULL NORMAL; do
  rm -f $D/t.db*
  { echo "PRAGMA journal_mode=WAL; PRAGMA synchronous=$sync;"
    echo "CREATE TABLE t(id INTEGER PRIMARY KEY, v TEXT);"
    seq 10000 | sed "s/.*/INSERT INTO t(v) VALUES ('row &');/"; } > $D/in.sql
  s=$(date +%s.%N); sqlite3 $D/t.db < $D/in.sql >/dev/null; e=$(date +%s.%N)
  echo "$L sqlite $(sqlite3 --version | cut -d' ' -f1) WAL sync=$sync 10000 autocommit inserts: $(echo "$e - $s" | bc) s ($(echo "10000 / ($e - $s)" | bc) commits/s)"
done
rm -f $D/t.db*
s=$(date +%s.%N)
sqlite3 $D/t.db "PRAGMA journal_mode=WAL; CREATE TABLE t(id INTEGER PRIMARY KEY, v TEXT);
  BEGIN; WITH RECURSIVE c(x) AS (SELECT 1 UNION ALL SELECT x+1 FROM c WHERE x<1000000)
  INSERT INTO t(v) SELECT 'row ' || x FROM c; COMMIT;" >/dev/null
e=$(date +%s.%N)
echo "$L sqlite WAL 1,000,000 rows in one transaction: $(echo "$e - $s" | bc) s"
rm -f $D/t.db* $D/in.sql
