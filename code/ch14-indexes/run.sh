#!/bin/sh
# Chapter 14 on your own machine. The users app of chapter 13 makes 1,000
# users; then the Pune query before and after an index (EXPLAIN, counts
# of instructions and page fetches), index_seek against its reference
# program, a covering index, 2,000 posts and the posts of one author
# through an index, what each index costs a write, constraints, ORDER BY
# in memory and spilled to disk, GROUP BY, an UPDATE of the key, and
# platodb check on every index. All of it runs on the native build and,
# with wasmtime on the PATH, on the wasm32-wasip2 build, and the two
# outputs must be identical. Then the kill -9 loop with SQL and two
# indexes, the sqllogictest files (downloaded once into slt/, checked by
# SHA-256), the conformance suite on both builds, and, if SQLITE3 names a
# sqlite3 shell, the same statements in SQLite, with its plans and VM
# steps. WORK names the folder for
# the files (default: work/ here).
set -e
HERE=$(cd "$(dirname "$0")" && pwd)
cd "$HERE/../platodb"
C="$PWD"
cargo build -q --locked --release -p platodb-cli -p platodb-conformance
cargo build -q --locked --release -p platodb --example users
T="$C/target/release"
WORK=${WORK:-$HERE/work}
rm -rf "$WORK"
mkdir -p "$WORK/native" "$WORK/wasm"

# The same commands for both builds: $1 runs platodb, $2 the users app.
# Errors (stderr) are part of the story, so they go to the output.
story() {
  P=$1
  APP=$2
  echo "-- 1,000 users (chapter 13's users app)"
  $APP app.db users.sql 2>&1 | tail -1
  echo "-- the Pune query without an index, then with one"
  PLATODB_PAGES=1 $P sql app.db \
    "SELECT name FROM users WHERE city = 'Pune'" 2>&1 | tail -1
  $P sql app.db "CREATE INDEX users_city ON users (city)" 2>&1
  $P sql app.db "EXPLAIN SELECT name FROM users WHERE city = 'Pune'" 2>&1
  PLATODB_PAGES=1 $P sql app.db \
    "SELECT name FROM users WHERE city = 'Pune'" 2>&1 | tail -1
  echo "-- index_seek as its reference program"
  PLATODB_REFERENCE=1 $P sql app.db \
    "EXPLAIN SELECT name FROM users WHERE city = 'Pune'" 2>&1 | tail -10
  PLATODB_PAGES=1 PLATODB_REFERENCE=1 $P sql app.db \
    "SELECT name FROM users WHERE city = 'Pune'" 2>&1 | tail -1
  echo "-- a covering index"
  $P sql app.db "CREATE INDEX users_city_name ON users (city, name)" 2>&1
  $P sql app.db "EXPLAIN SELECT name FROM users WHERE city = 'Pune'" 2>&1 |
    tail -9
  PLATODB_PAGES=1 $P sql app.db \
    "SELECT name FROM users WHERE city = 'Pune'" 2>&1 | tail -1
  echo "-- 2,000 posts, and the posts of author 42"
  $P sql app.db < "$HERE/posts.sql" 2>&1
  PLATODB_PAGES=1 $P sql app.db \
    "SELECT id, title FROM posts WHERE author = 42" 2>&1 | tail -1
  $P sql app.db "CREATE INDEX posts_author ON posts (author)" 2>&1
  PLATODB_PAGES=1 $P sql app.db \
    "SELECT id, title FROM posts WHERE author = 42" 2>&1 | tail -4
  echo "-- what each index costs a write"
  $P sql app.db "INSERT INTO posts VALUES (2001, 42, 'one more', 0)" 2>&1
  $P sql app.db "CREATE INDEX posts_likes ON posts (likes)" 2>&1
  $P sql app.db "INSERT INTO posts VALUES (2002, 42, 'and another', 0)" 2>&1
  $P sql app.db "UPDATE posts SET title = 'edited' WHERE id = 2002" 2>&1
  $P sql app.db "UPDATE posts SET likes = likes + 1 WHERE id = 2002" 2>&1
  $P sql app.db "EXPLAIN UPDATE posts SET likes = likes + 1 WHERE id = 2002" \
    2>&1 | grep -v '^\.reg'
  $P sql app.db "DELETE FROM posts WHERE id > 2000" 2>&1
  echo "-- constraints"
  $P sql app.db < "$HERE/constraints.sql" 2>&1 || true
  echo "-- ORDER BY and LIMIT: the sorter in memory, then spilled"
  $P sql app.db "SELECT name, city FROM users ORDER BY city DESC, name
    LIMIT 4" 2>&1
  PLATODB_SORT_MEM=16384 $P sql app.db "SELECT name, city FROM users
    ORDER BY city DESC, name LIMIT 4" 2>&1
  PLATODB_SORT_MEM=16384 $P sql app.db "SELECT title FROM posts
    ORDER BY title" 2>&1 | tail -1
  echo "-- GROUP BY and aggregates"
  $P sql app.db "SELECT city, count(*), min(name), max(name) FROM users
    GROUP BY city ORDER BY 2 DESC, city LIMIT 5" 2>&1
  $P sql app.db "SELECT author, count(*), sum(likes), avg(likes)
    FROM posts WHERE author = 42 GROUP BY author" 2>&1
  echo "-- an UPDATE of the key, through the index it changes"
  $P sql app.db "UPDATE users SET id = id + 1000 WHERE city = 'Pune'" 2>&1
  $P sql app.db "SELECT count(*), min(id) FROM users WHERE city = 'Pune'" \
    2>&1
  echo "-- every index against its table"
  $P check app.db 2>&1 | tail -6
}

echo "== native build"
(cd "$WORK/native" &&
  story "$T/platodb" "$T/examples/users") | tee "$WORK/story-native.txt"
W=
if command -v wasmtime >/dev/null 2>&1; then
  echo "== wasm32-wasip2 build under wasmtime"
  cargo build -q --locked --release --target wasm32-wasip2 \
    -p platodb-cli -p platodb-conformance
  cargo build -q --locked --release --target wasm32-wasip2 \
    -p platodb --example users
  W="$C/target/wasm32-wasip2/release"
  E="--env PLATODB_PAGES --env PLATODB_REFERENCE --env PLATODB_SORT_MEM"
  (cd "$WORK/wasm" && story "wasmtime run --dir . $E $W/platodb.wasm" \
    "wasmtime run --dir . $W/examples/users.wasm") \
    > "$WORK/story-wasm.txt"
  cmp "$WORK/story-native.txt" "$WORK/story-wasm.txt" &&
    echo "the wasm32-wasip2 build printed the same $(wc -l \
      < "$WORK/story-wasm.txt" | tr -d ' ') lines"
fi

echo "== kill -9 during SQL writes to a table with two indexes (native)"
(cd "$WORK" && "$T/platodb" init crash.db > /dev/null &&
  "$T/platodb" debug sqlcrash crash.db kills=${KILLS:-100} &&
  "$T/platodb" check crash.db | tail -3)

echo "== sqllogictest: three files of the index/ suite"
SLT="$HERE/slt"
BASE=https://raw.githubusercontent.com/gregrahn/sqllogictest
BASE=$BASE/c93ac416f05635ff5cc490009add936d9753d01d/test/index
sha() {
  if command -v sha256sum >/dev/null 2>&1; then sha256sum "$1"
  else shasum -a 256 "$1"; fi | cut -c1-64
}
FILES=
for f in "delete/1 d9589860a9111f5abca7027c1b41fdcbc268d129748e788cd612905f09bce008" \
  "orderby/10 803eaa3197d04e871be2b9be9763d3e1a64d2bfd4358852a5425b36dfe36165d" \
  "between/1 1303814093ce3643286131731bb8d88877959ef5d61832bec329273476809256"; do
  set -- $f
  name=$(echo "$1" | tr / _).test
  mkdir -p "$SLT"
  if [ ! -f "$SLT/$name" ]; then
    curl -fsSL -o "$SLT/$name" "$BASE/$1/slt_good_0.test" || rm -f "$SLT/$name"
  fi
  if [ -f "$SLT/$name" ] && [ "$(sha "$SLT/$name")" = "$2" ]; then
    FILES="$FILES $name"
  else
    echo "$name: not downloaded or not the expected file; skipped"
  fi
done
if [ -n "$FILES" ]; then
  (cd "$SLT" && "$T/platodb-conformance" --slt $FILES) |
    tee "$WORK/slt-native.txt"
  if [ -n "$W" ]; then
    (cd "$SLT" && wasmtime run --dir . "$W/platodb-conformance.wasm" \
      --slt $FILES) > "$WORK/slt-wasm.txt"
    cmp "$WORK/slt-native.txt" "$WORK/slt-wasm.txt" &&
      echo "the wasm32-wasip2 build gave the same counts"
  fi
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
  echo "== the same statements in SQLite"
  "$SQLITE3" -version | cut -c1-20
  DB="$WORK/users.sqlite"
  "$SQLITE3" "$DB" < "$WORK/native/users.sql"
  sq() { "$SQLITE3" "$DB" "$@" 2>&1; }
  # The VM steps of one statement: SQLite's count of its instructions.
  steps() { printf '.stats vmstep\n%s;\n' "$1" | "$SQLITE3" "$DB" | tail -1; }
  PUNE="SELECT name FROM users WHERE city = 'Pune'"
  BY42="SELECT id, title FROM posts WHERE author = 42"
  echo "-- the Pune query without an index, then with one"
  steps "$PUNE"
  sq "CREATE INDEX users_city ON users (city)"
  sq "EXPLAIN QUERY PLAN $PUNE"
  sq "EXPLAIN $PUNE"
  steps "$PUNE"
  echo "-- a covering index"
  sq "CREATE INDEX users_city_name ON users (city, name)"
  sq "EXPLAIN QUERY PLAN $PUNE"
  steps "$PUNE"
  echo "-- posts, and the posts of author 42"
  sed 's/int PRIMARY KEY/INTEGER PRIMARY KEY/' "$HERE/posts.sql" | sq
  steps "$BY42"
  sq "CREATE INDEX posts_author ON posts (author)"
  sq "EXPLAIN QUERY PLAN $BY42"
  steps "$BY42"
  echo "-- an INSERT with two indexes"
  sq "CREATE INDEX posts_likes ON posts (likes)"
  sq "EXPLAIN INSERT INTO posts VALUES (2002, 42, 'and another', 0)"
  echo "-- ORDER BY with LIMIT, GROUP BY"
  ORD="SELECT name, city FROM users ORDER BY city DESC, name LIMIT 4"
  sq "EXPLAIN QUERY PLAN $ORD"
  sq "EXPLAIN $ORD"
  sq "EXPLAIN QUERY PLAN SELECT city, count(*), min(name), max(name)
    FROM users GROUP BY city ORDER BY 2 DESC, city LIMIT 5"
  echo "-- constraints"
  sed 's/int PRIMARY KEY/INTEGER PRIMARY KEY/' "$HERE/constraints.sql" | sq || true
else
  echo "SQLITE3 is not set: the SQLite comparison is skipped (README.md)"
fi
