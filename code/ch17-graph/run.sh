#!/bin/sh
# Chapter 17 on your own machine. The follows example writes 100,000
# users and 550,068 follows into two ordinary tables. Then the same
# questions as joins and as graph patterns: one hop as chapter 15's
# join; CREATE GRAPH over the two tables, and its index for walking
# backwards; one hop as a GRAPH_TABLE pattern, its plan and its program,
# with the intrinsic expand and with its reference program; a
# celebrity's followers (backwards); friends of friends (two hops);
# walks of one to three hops and of one to six, and what fuel does to a
# long one; a pattern with no bound, refused by the parser, and a walk
# with no bound written in assembly, refused by the verifier. All of it
# on the native build and, with wasmtime on the PATH, on the
# wasm32-wasip2 build: the two outputs must be identical. Then the
# conformance suite on both builds, and, if SQLITE3 names a sqlite3
# shell, the same walks in SQLite as recursive CTEs. WORK names the
# folder for the files (default: work/ here).
set -e
HERE=$(cd "$(dirname "$0")" && pwd)
cd "$HERE/../platodb"
C="$PWD"
cargo build -q --locked --release -p platodb-cli -p platodb-conformance
cargo build -q --locked --release -p platodb --example follows
T="$C/target/release"
WORK=${WORK:-$HERE/work}
rm -rf "$WORK"
mkdir -p "$WORK/native" "$WORK/wasm"
cp "$HERE/chase.pasm" "$WORK/native/"
cp "$HERE/chase.pasm" "$WORK/wasm/"

JOIN1="SELECT u.id, u.name, u.city, f.since FROM follows f
  JOIN users u ON u.id = f.dst WHERE f.src = 4242"
HOP1="SELECT * FROM GRAPH_TABLE (social
  MATCH (a IS users WHERE a.id = 4242)-[e IS follows]->(b IS users)
  COLUMNS (b.id, b.name, b.city, e.since))"
FANS="SELECT count(*) FROM GRAPH_TABLE (social
  MATCH (c WHERE c.id = 7)<-[IS follows]-(f) COLUMNS (f.id))"
FOF="SELECT count(*) FROM GRAPH_TABLE (social
  MATCH (a WHERE a.id = 4242)->(b)->(c) COLUMNS (c.id))"
FOF_JOIN="SELECT count(*) FROM follows f1, follows f2
  WHERE f1.src = 4242 AND f2.src = f1.dst"
FOF_DISTINCT="SELECT c FROM GRAPH_TABLE (social
  MATCH (a WHERE a.id = 4242)->(b)->(c) COLUMNS (c.id AS c)) GROUP BY c"
WALK3="SELECT count(*) FROM GRAPH_TABLE (social
  MATCH (a WHERE a.id = 4242)-[IS follows]->{1,3}(b) COLUMNS (b.id))"
WALK3_DISTINCT="SELECT b FROM GRAPH_TABLE (social
  MATCH (a WHERE a.id = 4242)-[IS follows]->{1,3}(b) COLUMNS (b.id AS b))
  GROUP BY b"
WALK6="SELECT count(*) FROM GRAPH_TABLE (social
  MATCH (a WHERE a.id = 4242)-[IS follows]->{1,6}(b) COLUMNS (b.id))"
NOBOUND="SELECT count(*) FROM GRAPH_TABLE (social
  MATCH (a WHERE a.id = 4242)-[IS follows]->{1,}(b) COLUMNS (b.id))"

# The same commands for both builds: $1 runs platodb, $2 the follows
# example. Errors (stderr) are part of the story, so they go to the output.
story() {
  P=$1
  APP=$2
  echo "-- 100,000 users and who follows whom"
  $APP follows.db 100000 follows-sqlite.sql users-pg.tsv follows-pg.tsv 2>&1
  $P check follows.db 2>&1 | tail -1
  echo "-- one hop, as chapter 15 wrote it: a join"
  PLATODB_PAGES=1 $P sql follows.db "$JOIN1" 2>&1
  echo "-- the graph: a definition over the two tables"
  $P sql follows.db "EXPLAIN CREATE GRAPH social
    EDGE follows FROM users TO users" 2>&1
  $P sql follows.db "CREATE GRAPH social
    EDGE follows FROM users TO users" 2>&1
  $P sql follows.db "SELECT definition FROM platodb_graph" 2>&1
  $P check follows.db 2>&1 | grep index
  echo "-- one hop, as a pattern"
  $P sql follows.db "EXPLAIN QUERY PLAN $HOP1" 2>&1
  PLATODB_PAGES=1 $P sql follows.db "$HOP1" 2>&1
  $P sql follows.db "EXPLAIN $HOP1" 2>&1 | grep -v '^\.reg'
  echo "-- expand and its reference program"
  PLATODB_REFERENCE=1 PLATODB_PAGES=1 $P sql follows.db "$HOP1" 2>&1
  PLATODB_REFERENCE=1 $P sql follows.db "EXPLAIN $HOP1" 2>&1 |
    grep -v '^\.reg'
  echo "-- backwards: a celebrity's followers"
  $P sql follows.db "EXPLAIN ANALYZE $FANS" 2>&1
  PLATODB_PAGES=1 $P sql follows.db "$FANS" 2>&1
  echo "-- two hops: friends of friends"
  PLATODB_PAGES=1 $P sql follows.db "$FOF" 2>&1
  PLATODB_PAGES=1 $P sql follows.db "$FOF_JOIN" 2>&1
  $P sql follows.db "EXPLAIN ANALYZE $FOF_DISTINCT" 2>&1
  echo "-- walks of one to three hops"
  $P sql follows.db "EXPLAIN QUERY PLAN $WALK3" 2>&1
  PLATODB_PAGES=1 $P sql follows.db "$WALK3" 2>&1
  $P sql follows.db "EXPLAIN $WALK3" 2>&1 | grep -v '^\.reg'
  $P sql follows.db "EXPLAIN ANALYZE $WALK3_DISTINCT" 2>&1
  PLATODB_REFERENCE=1 PLATODB_PAGES=1 $P sql follows.db "$WALK3" 2>&1
  echo "-- six hops, and fuel"
  PLATODB_PAGES=1 $P sql follows.db "$WALK6" 2>&1
  PLATODB_FUEL=100000 $P sql follows.db "$WALK6" 2>&1 || true
  echo "-- no bound"
  $P sql follows.db "$NOBOUND" 2>&1 || true
  $P verify chase.pasm 2>&1 || true
  PLATODB_VERIFY=off PLATODB_FUEL=2000 $P run follows.db chase.pasm 7 \
    2>&1 | tail -4 || true
  $P check follows.db 2>&1 | tail -1
}

echo "== native build"
(cd "$WORK/native" &&
  story "$T/platodb" "$T/examples/follows") | tee "$WORK/story-native.txt"
W=
if command -v wasmtime >/dev/null 2>&1; then
  echo "== wasm32-wasip2 build under wasmtime"
  cargo build -q --locked --release --target wasm32-wasip2 \
    -p platodb-cli -p platodb-conformance
  cargo build -q --locked --release --target wasm32-wasip2 \
    -p platodb --example follows
  W="$C/target/wasm32-wasip2/release"
  E="--env PLATODB_PAGES --env PLATODB_REFERENCE --env PLATODB_FUEL"
  E="$E --env PLATODB_VERIFY"
  (cd "$WORK/wasm" && story "wasmtime run --dir . $E $W/platodb.wasm" \
    "wasmtime run --dir . $W/examples/follows.wasm") \
    > "$WORK/story-wasm.txt"
  cmp "$WORK/story-native.txt" "$WORK/story-wasm.txt" &&
    echo "the wasm32-wasip2 build printed the same $(wc -l \
      < "$WORK/story-wasm.txt" | tr -d ' ') lines"
  cmp "$WORK/native/follows-pg.tsv" "$WORK/wasm/follows-pg.tsv" &&
    echo "and wrote the same follows"
fi

echo "== the conformance suite"
"$T/platodb-conformance" "$C/conformance" \
  --transcript "$WORK/suite-native.txt" | tail -2
if [ -n "$W" ]; then
  echo "== the same, wasm32-wasip2 build"
  wasmtime run --dir "$C/conformance::conformance" --dir "$WORK::work" \
    "$W/platodb-conformance.wasm" conformance \
    --transcript work/suite-wasm.txt | tail -2
  cmp "$WORK/suite-native.txt" "$WORK/suite-wasm.txt" &&
    echo "suite: native and wasm identical, $(wc -l \
      < "$WORK/suite-wasm.txt" | tr -d ' ') lines"
fi

if [ -n "$SQLITE3" ]; then
  echo "== the same walks in SQLite, as recursive CTEs"
  "$SQLITE3" -version | cut -c1-20
  DB="$WORK/follows.sqlite"
  "$SQLITE3" "$DB" < "$WORK/native/follows-sqlite.sql"
  sq() { "$SQLITE3" "$DB" "$@" 2>&1; }
  # The VM steps of one statement: SQLite's count of its instructions.
  steps() { printf '.stats vmstep\n%s;\n' "$1" | "$SQLITE3" "$DB" | tail -1; }
  sq "SELECT count(*) FROM users" "SELECT count(*) FROM follows"
  sq "PRAGMA page_count"
  sq "CREATE INDEX follows_dst ON follows (dst)" "PRAGMA page_count"
  R3="WITH RECURSIVE w(v, d) AS (SELECT 4242, 0 UNION ALL
    SELECT f.dst, w.d + 1 FROM w JOIN follows f ON f.src = w.v
    WHERE w.d < 3)"
  R6="WITH RECURSIVE w(v, d) AS (SELECT 4242, 0 UNION ALL
    SELECT f.dst, w.d + 1 FROM w JOIN follows f ON f.src = w.v
    WHERE w.d < 6)"
  for q in "SELECT u.id, u.name FROM follows f JOIN users u
    ON u.id = f.dst WHERE f.src = 4242" \
    "SELECT count(*) FROM follows WHERE dst = 7" \
    "SELECT count(*) FROM follows f1, follows f2
    WHERE f1.src = 4242 AND f2.src = f1.dst" \
    "$R3 SELECT count(*) FROM w WHERE d >= 1" \
    "$R3 SELECT count(DISTINCT v) FROM w WHERE d >= 1" \
    "$R6 SELECT count(*) FROM w WHERE d >= 1"; do
    sq "EXPLAIN QUERY PLAN $q"
    sq "$q"
    steps "$q"
  done
  echo "-- UNION ALL with no bound goes on until something stops it"
  q="WITH RECURSIVE w(v) AS (SELECT 4242 UNION ALL
    SELECT f.dst FROM w JOIN follows f ON f.src = w.v)
    SELECT count(*) FROM (SELECT v FROM w LIMIT 1000000)"
  sq "$q"
  steps "$q"
  echo "-- UNION keeps each user once, so it ends: everyone reachable"
  q="WITH RECURSIVE r(v) AS (SELECT 4242 UNION
    SELECT f.dst FROM r JOIN follows f ON f.src = r.v)
    SELECT count(*) FROM r"
  sq "$q"
  steps "$q"
else
  echo "SQLITE3 is not set: the SQLite comparison is skipped (README.md)"
fi
