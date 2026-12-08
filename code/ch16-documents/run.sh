#!/bin/sh
# Chapter 16 on your own machine. The profiles example writes 100,000
# profiles, as JSON documents, into a collection. Then queries by path:
# a lookup by handle and a count by city, first with no index (every
# document read), then with a path index on each path; ANALYZE and the
# statistics of an indexed path; the links of every profile as rows
# with JSON_TABLE, and JSON_EXISTS with a filter; a write that keeps the
# path indexes in step; a document joined to a SQL table; and the same
# profiles shredded into two tables. All of it on the native build and,
# with wasmtime on the PATH, on the wasm32-wasip2 build: the two outputs
# must be identical. Then the conformance suite on both builds, and, if
# SQLITE3 names a sqlite3 shell, the same documents in SQLite (as its
# JSONB). WORK names the folder for the files (default: work/ here).
set -e
HERE=$(cd "$(dirname "$0")" && pwd)
cd "$HERE/../platodb"
C="$PWD"
cargo build -q --locked --release -p platodb-cli -p platodb-conformance
cargo build -q --locked --release -p platodb --example profiles
T="$C/target/release"
WORK=${WORK:-$HERE/work}
rm -rf "$WORK"
mkdir -p "$WORK/native" "$WORK/wasm"

HANDLE="SELECT JSON_VALUE(doc, '\$.name') FROM profiles
  WHERE JSON_VALUE(doc, '\$.handle') = 'raan4242'"
CITY="SELECT count(*) FROM profiles WHERE JSON_VALUE(doc, '\$.city') = 'Tartu'"
KINDS="SELECT jt.kind, count(*) FROM profiles p, JSON_TABLE(p.doc,
  '\$.links[*]' COLUMNS (kind text PATH '\$.kind')) AS jt GROUP BY jt.kind"
MASTODON="SELECT count(*) FROM profiles
  WHERE JSON_EXISTS(doc, '\$.links ? (@.kind == \"mastodon\")')"
COUNTRY="SELECT c.country, count(*) FROM profiles p JOIN cities c
  ON c.name = JSON_VALUE(p.doc, '\$.city') GROUP BY c.country"

# The same commands for both builds: $1 runs platodb, $2 the profiles
# example. Errors (stderr) are part of the story, so they go to the output.
story() {
  P=$1
  APP=$2
  echo "-- 100,000 profiles"
  $APP profiles.db 100000 profiles-sqlite.sql profiles-pg.tsv 2>&1
  $P check profiles.db 2>&1 | tail -1
  echo "-- by path, no index"
  $P sql profiles.db "EXPLAIN QUERY PLAN $HANDLE" 2>&1
  PLATODB_PAGES=1 $P sql profiles.db "$HANDLE" 2>&1
  $P sql profiles.db "EXPLAIN $HANDLE" 2>&1 | grep -v '^\.reg'
  PLATODB_PAGES=1 $P sql profiles.db "$CITY" 2>&1
  echo "-- arrays: JSON_TABLE and JSON_EXISTS"
  $P sql profiles.db "EXPLAIN QUERY PLAN $KINDS" 2>&1
  PLATODB_PAGES=1 $P sql profiles.db "$KINDS" 2>&1
  PLATODB_PAGES=1 $P sql profiles.db "$MASTODON" 2>&1
  echo "-- a path index on each path"
  $P sql profiles.db "CREATE INDEX profiles_handle ON profiles
    (JSON_VALUE(doc, '\$.handle'))" 2>&1
  $P sql profiles.db "CREATE INDEX profiles_city ON profiles
    (JSON_VALUE(doc, '\$.city'))" 2>&1
  $P check profiles.db 2>&1 | tail -3
  $P sql profiles.db "EXPLAIN QUERY PLAN $HANDLE" 2>&1
  PLATODB_PAGES=1 $P sql profiles.db "$HANDLE" 2>&1
  $P sql profiles.db "EXPLAIN $HANDLE" 2>&1 | grep -v '^\.reg'
  $P sql profiles.db "EXPLAIN QUERY PLAN $CITY" 2>&1
  PLATODB_PAGES=1 $P sql profiles.db "$CITY" 2>&1
  echo "-- ANALYZE: the statistics of an indexed path"
  $P sql profiles.db "ANALYZE" 2>&1
  $P sql profiles.db "SELECT col, nulls, distinct_values, common_values,
    common_counts FROM platodb_stat WHERE col <> 'id'" 2>&1
  $P sql profiles.db "EXPLAIN ANALYZE $CITY" 2>&1
  echo "-- a write keeps the path indexes in step"
  $P sql profiles.db "UPDATE profiles SET doc = '{\"handle\": \"raan4242\",
    \"name\": \"Raan\", \"city\": \"Tartu\", \"age\": 30}'
    WHERE id = 4242" 2>&1
  $P sql profiles.db "$CITY" 2>&1
  $P check profiles.db 2>&1 | grep index
  echo "-- a document and a table, in one statement"
  $P sql profiles.db "CREATE TABLE cities (name text PRIMARY KEY,
    country text)" 2>&1
  $P sql profiles.db "INSERT INTO cities VALUES ('Pune', 'India'),
    ('Lisbon', 'Portugal'), ('Austin', 'USA'), ('Nairobi', 'Kenya'),
    ('Osaka', 'Japan'), ('Recife', 'Brazil'), ('Cork', 'Ireland'),
    ('Tartu', 'Estonia')" 2>&1
  $P sql profiles.db "EXPLAIN QUERY PLAN $COUNTRY" 2>&1
  PLATODB_PAGES=1 $P sql profiles.db "$COUNTRY ORDER BY 2 DESC" 2>&1
  $P check profiles.db 2>&1 | tail -1
  echo "-- shredded: the same profiles as rows of two tables"
  $P sql profiles.db "CREATE TABLE people (id int PRIMARY KEY,
    handle text, name text, city text, age int)" 2>&1
  $P sql profiles.db "INSERT INTO people SELECT id,
    JSON_VALUE(doc, '\$.handle'), JSON_VALUE(doc, '\$.name'),
    JSON_VALUE(doc, '\$.city'), JSON_VALUE(doc, '\$.age' RETURNING int)
    FROM profiles" 2>&1
  $P check profiles.db 2>&1 | tail -1
  $P sql profiles.db "CREATE TABLE links (id int, n int, kind text,
    url text, PRIMARY KEY (id, n))" 2>&1
  $P sql profiles.db "INSERT INTO links SELECT p.id, jt.n, jt.kind,
    jt.url FROM profiles p, JSON_TABLE(p.doc, '\$.links[*]' COLUMNS
    (n FOR ORDINALITY, kind text PATH '\$.kind', url text PATH '\$.url'))
    AS jt" 2>&1
  $P check profiles.db 2>&1 | tail -1
  PLATODB_PAGES=1 $P sql profiles.db "SELECT count(*) FROM people
    WHERE city = 'Tartu'" 2>&1
  PLATODB_PAGES=1 $P sql profiles.db "SELECT kind, count(*) FROM links
    GROUP BY kind" 2>&1
}

echo "== native build"
(cd "$WORK/native" &&
  story "$T/platodb" "$T/examples/profiles") | tee "$WORK/story-native.txt"
W=
if command -v wasmtime >/dev/null 2>&1; then
  echo "== wasm32-wasip2 build under wasmtime"
  cargo build -q --locked --release --target wasm32-wasip2 \
    -p platodb-cli -p platodb-conformance
  cargo build -q --locked --release --target wasm32-wasip2 \
    -p platodb --example profiles
  W="$C/target/wasm32-wasip2/release"
  E="--env PLATODB_PAGES"
  (cd "$WORK/wasm" && story "wasmtime run --dir . $E $W/platodb.wasm" \
    "wasmtime run --dir . $W/examples/profiles.wasm") \
    > "$WORK/story-wasm.txt"
  cmp "$WORK/story-native.txt" "$WORK/story-wasm.txt" &&
    echo "the wasm32-wasip2 build printed the same $(wc -l \
      < "$WORK/story-wasm.txt" | tr -d ' ') lines"
  cmp "$WORK/native/profiles-pg.tsv" "$WORK/wasm/profiles-pg.tsv" &&
    echo "and wrote the same documents"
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
  echo "== the same documents in SQLite, as its JSONB"
  "$SQLITE3" -version | cut -c1-20
  DB="$WORK/profiles.sqlite"
  "$SQLITE3" "$DB" < "$WORK/native/profiles-sqlite.sql"
  sq() { "$SQLITE3" "$DB" "$@" 2>&1; }
  # The VM steps of one statement: SQLite's count of its instructions.
  steps() { printf '.stats vmstep\n%s;\n' "$1" | "$SQLITE3" "$DB" | tail -1; }
  sq "SELECT count(*), sum(length(json(doc))), sum(length(doc))
    FROM profiles"
  sq "PRAGMA page_size" "PRAGMA page_count"
  sq "SELECT json(doc) FROM profiles WHERE id = 1"
  H="SELECT doc ->> '\$.name' FROM profiles
    WHERE doc ->> '\$.handle' = 'raan4242'"
  CT="SELECT count(*) FROM profiles WHERE doc ->> '\$.city' = 'Tartu'"
  K="SELECT l.value ->> '\$.kind', count(*) FROM profiles p,
    json_each(p.doc, '\$.links') AS l GROUP BY 1"
  echo "-- by path, no index"
  for q in "$H" "$CT" "$K"; do
    sq "EXPLAIN QUERY PLAN $q"
    sq "$q"
    steps "$q"
  done
  echo "-- an index on each path"
  sq "CREATE INDEX profiles_handle ON profiles (doc ->> '\$.handle')"
  sq "CREATE INDEX profiles_city ON profiles (doc ->> '\$.city')"
  sq "PRAGMA page_count"
  for q in "$H" "$CT"; do
    sq "EXPLAIN QUERY PLAN $q"
    steps "$q"
  done
  echo "-- the same path, written with json_extract"
  sq "EXPLAIN QUERY PLAN SELECT count(*) FROM profiles
    WHERE json_extract(doc, '\$.city') = 'Tartu'"
  echo "-- what SQLite keeps of a document"
  sq "SELECT json(jsonb('{\"b\": 1, \"a\": [true, null, 1e2], \"b\": 2}'))"
else
  echo "SQLITE3 is not set: the SQLite comparison is skipped (README.md)"
fi
