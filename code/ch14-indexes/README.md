# Chapter 14: Indexes, writes and sorting

The chapter gives platodb **secondary indexes** (`platodb-sql/src/index.rs`: an entry per row, key = indexed
columns then the primary key, value = the row's key; unique indexes leave the key out unless a column is NULL),
the first **intrinsic**, `index_seek`, with its reference program in core instructions
(`platodb-vm/src/intrinsic.rs`), **UPDATE**, **DELETE**, `INSERT ... SELECT` and **constraints** (NOT NULL with the
new `fail` instruction, primary keys and unique indexes per row; `platodb-sql/src/write.rs`), and the **sorter**, a
cursor that sorts, with a memory budget and an external merge when it spills (`platodb-vm/src/sort.rs`), used by
`ORDER BY`, `LIMIT`/`OFFSET`, `GROUP BY` and the aggregates (`platodb-sql/src/query.rs`). New instructions:
`fail`, `starts_with`, `desc_key`, `concat`, `like`, `index_seek`; `cast` reads text at run time
(`platodb-vm/src/input.rs`). Access paths are fixed rules: a primary key seek, the longest key prefix of the primary
key or an index (a covering index reads no table), or a full scan.

New on the command line: `platodb check` checks every index against its table; `platodb sql` prints the pairs a
statement sorted and the runs it spilled, with `PLATODB_SORT_MEM=BYTES`, `PLATODB_PAGES=1` (page fetches) and
`PLATODB_REFERENCE=1` (intrinsics as their reference programs); `platodb debug sqlcrash FILE [kills=N]` is chapter
6's kill -9 loop with SQL statements on a table with two indexes. `platodb-conformance` gains `--vm FILE` and `--slt
FILE...` (a sqllogictest runner), and the suite gains `sql/index.sql`, `constraints.sql`, `update.sql`,
`order.sql`, `text.sql` and `vm/sorter.pasm`: 28 files, 429 cases.

Files here: `run.sh`/`run.ps1` (the chapter's story), `build.sh`/`build.ps1` (all tests), `posts.sql` (2,000 posts
from the users app's users), `constraints.sql` (NOT NULL and UNIQUE), `pg.sql` (the same statements in
PostgreSQL 19). `run.sh` downloads three sqllogictest files once into `slt/` (not committed) and checks their
SHA-256.

**Machine:** your own, any OS. No timings: every number printed is a count. `pg.sql` ran on a small lab VM with
PostgreSQL 19 (any PostgreSQL 19 will do). The kill -9 loop runs on the native build only (it starts processes).

## Run it

```
$ ./build.sh        # all tests (Windows: .\build.ps1)
$ ./run.sh          # the story, native and wasm32-wasip2 (Windows: .\run.ps1)
```

With `SQLITE3=/path/to/sqlite3` set, `run.sh` also loads the same users and posts into SQLite and prints its plans,
programs and VM steps (3.54.1 was used for the book). With wasmtime on the PATH it compares the native and
wasm32-wasip2 builds. `KILLS=N` sets the kill -9 loop's kills (100).

By hand, from `code/platodb` after `cargo build --release` (`P=target/release/platodb`):

```
$ cargo run --release --example users app.db users.sql
$ PLATODB_PAGES=1 $P sql app.db "SELECT name FROM users WHERE city = 'Pune'"
$ $P sql app.db "CREATE INDEX users_city ON users (city)"
$ $P sql app.db "EXPLAIN SELECT name FROM users WHERE city = 'Pune'"
$ PLATODB_REFERENCE=1 $P sql app.db "EXPLAIN SELECT name FROM users WHERE city = 'Pune'"
$ $P sql app.db < ../ch14-indexes/posts.sql
$ PLATODB_SORT_MEM=16384 $P sql app.db "SELECT title FROM posts ORDER BY title"
$ $P check app.db
$ $P init crash.db && $P debug sqlcrash crash.db kills=100
$ cargo run --release -p platodb-conformance -- --sql conformance/sql/update.sql
$ cargo run --release -p platodb-conformance -- --slt ../ch14-indexes/slt/delete_1.test
$ sed 's/INTEGER/bigint/g' users.sql | psql -X -q && psql -X -a -f ../ch14-indexes/pg.sql
```

PowerShell: `$env:PLATODB_PAGES = '1'` before the command instead of the `NAME=value` prefix, and
`Get-Content posts.sql | & $P sql app.db` instead of `<`.

## What you should see

On the users app's 1,000 users, the Pune query (120 rows) takes 5,245 instructions and 3,033 page fetches without
an index; with `users_city`, 970 instructions and 981 page fetches; with `index_seek` run as its reference program,
1,330 instructions (the same 981 fetches); with the covering index `users_city_name`, 730 instructions and 264
fetches. The 20 posts of author 42 among 2,000: 10,085 instructions and 6,054 fetches by a full scan, 210 and 187
through `posts_author`. An insert writes 2 keys with one index and 3 with two; an update of the title 1, of the
likes 3. The constraints: 23505 for a duplicate email, two NULL emails accepted, 23502 for a NULL name and a NULL
id, 23505 for `UPDATE accounts SET id = id + 1`. `ORDER BY` of 1,000 users: 1,000 pairs sorted; with 16 KiB of sort
memory, 4 runs (11 pages written, 4 read under `LIMIT 4`), the same rows; 2,000 titles in 7 runs (14 pages written
and read). `GROUP BY city`: Cork 134, Lisbon 132, Recife 129, Nairobi 128, Austin 126. The key update moves 120
users with 720 changes (the row and two index entries, each deleted and inserted). `platodb check` reports five
indexes, each with one entry per row. Native and wasm32-wasip2 print the same 162 lines. The kill -9 loop: 100
kills, every reported statement present, the table equal to the model and both indexes in step after each kill.
sqllogictest: `delete/1` 7,146 of 7,146 statements and 3,761 of 3,761 queries; `orderby/10` 9,660 of 10,020 queries
and `between/1` 8,400 of 10,000, every failure a subquery (0A000, chapter 15). The conformance suite: 28 files, 429
cases, all pass, transcript of 1,917 lines with CRC32C `3717b98d` on both builds. SQLite: 608 VM steps for the Pune
query with the index, 487 with the covering one; 6,067 and 128 for author 42.

## Results

`results/raw/ch14-*`: `ch14-run-mac.txt` (run.sh with SQLite), `ch14-build-mac.txt` (fmt, clippy on four targets,
the tests, the round trip, the intrinsic equivalence test), `ch14-verdicts-mac.txt` (chapter 11's verdicts on this
build, native and wasm identical), `ch14-earlier-mac.txt` (the earlier chapters' `run.sh` on this build),
`ch14-pg-db14pg.txt` (`pg.sql` on PostgreSQL 19.0).

Tests that read other chapters' folders: none new. `run.sh` reads this folder and runs the users app of
`platodb/platodb/examples/users.rs` (chapter 13's); the verdicts rerun uses `code/ch09-bytecode/*.pasm` as chapter
11 does.
