# Chapter 15: Joins, statistics and a planner

The chapter gives platodb **joins** (`FROM a, b`, `CROSS JOIN`, `[INNER] JOIN ... ON`), compiled to one program
with three methods: the **nested loop**, the **index nested loop** and the **hash join**. The hash join uses a new
kind of cursor, the **hash table** (`platodb-vm/src/hash.rs`, `.hash cN`), which splits its pairs into batches by
CRC32C when they outgrow the query memory, and one new instruction, `next_batch` (0x3b), which runs the probe side
once per batch. **`ANALYZE`** (`platodb-sql/src/stats.rs`) keeps per-column statistics in the table
`platodb_stat`: rows, NULLs, distinct values, width, the most common values and a histogram. The **planner**
(`platodb-sql/src/plan.rs`) estimates rows from them (or from PostgreSQL's default guesses), costs each access
path and join method in page fetches, and picks a join order by dynamic programming over sets of tables (greedy
beyond 10). Ranges (`<`, `<=`, `>`, `>=`, `BETWEEN`) on a key or an index become seeks. `EXPLAIN QUERY PLAN`
prints the plan with its estimates; `EXPLAIN ANALYZE` runs the statement and prints the actual rows of each step.

New on the command line: `platodb sql` prints the pairs hashed and, when a hash table spills, its batches and
pages; `PLATODB_DISABLE=hash,nested,index` switches join methods off (any subset), as PostgreSQL's
`enable_hashjoin` and `enable_nestloop` do. The conformance suite gains `sql/join.sql`, `sql/analyze.sql` and
`vm/hash.pasm`: 31 files, 490 cases. `platodb/tests/joins.rs` runs 18 joins under every mix of methods, with plenty
of memory and with 512 bytes, before and after `ANALYZE`, and checks that the rows never change.

Files here: `run.sh`/`run.ps1` (the chapter's story), `build.sh`/`build.ps1` (all tests), `follows.sql` (2,998
follows among the users app's users, a third of them of user 1), `pg.sql` (the same joins in PostgreSQL 19).
`run.sh` also reads `../ch14-indexes/posts.sql` (chapter 14's 2,000 posts) and downloads four sqllogictest files
once into `slt/` (not committed), checked by SHA-256: chapter 14's three and `select5.test`, whose queries join up
to 64 tables.

**Machine:** your own, any OS. No timings: every number printed is a count. `pg.sql` ran on a small lab VM with
PostgreSQL 19 (any PostgreSQL 19 will do).

## Run it

```
$ ./build.sh        # all tests (Windows: .\build.ps1)
$ ./run.sh          # the story, native and wasm32-wasip2 (Windows: .\run.ps1)
```

With `SQLITE3=/path/to/sqlite3` set, `run.sh` also loads the same users, posts and follows into SQLite and prints
its plans and VM steps (3.54.1 was used for the book). With wasmtime on the PATH it compares the native and
wasm32-wasip2 builds.

By hand, from `code/platodb` after `cargo build --release` (`P=target/release/platodb`):

```
$ cargo run --release --example users app.db users.sql
$ $P sql app.db < ../ch14-indexes/posts.sql
$ $P sql app.db < ../ch15-planner/follows.sql
$ TL="SELECT p.title FROM follows f JOIN posts p ON p.author = f.dst WHERE f.src = 42"
$ $P sql app.db "EXPLAIN QUERY PLAN $TL"
$ $P sql app.db "EXPLAIN $TL"
$ PLATODB_PAGES=1 PLATODB_DISABLE=hash $P sql app.db "$TL"
$ $P sql app.db "CREATE INDEX posts_author ON posts (author)"
$ $P sql app.db "EXPLAIN ANALYZE SELECT f.src, p.title FROM follows f JOIN posts p ON p.author = f.dst WHERE f.dst = 1"
$ $P sql app.db "ANALYZE"
$ $P sql app.db "SELECT * FROM platodb_stat WHERE tbl = 'follows'"
$ PLATODB_SORT_MEM=16384 PLATODB_DISABLE=index,nested $P sql app.db "SELECT count(*) FROM follows f JOIN posts p ON p.author = f.dst"
$ cargo run --release -p platodb-conformance -- --sql conformance/sql/join.sql
$ cargo run --release -p platodb-conformance -- --vm conformance/vm/hash.pasm
$ cargo run --release -p platodb-conformance -- --slt ../ch15-planner/slt/select5.test
$ cargo test --release -p platodb --test joins -- --nocapture
$ sed 's/INTEGER/bigint/g' users.sql | psql -X -q && psql -X -a -f ../ch15-planner/pg.sql
```

PowerShell: `$env:PLATODB_DISABLE = 'hash'` before the command instead of the `NAME=value` prefix (remove it
afterwards with `Remove-Item env:PLATODB_DISABLE`), and `Get-Content follows.sql | & $P sql app.db` instead of `<`.

## What you should see

The posts of the people user 42 follows (40 rows), with no index on `posts.author`: a hash join, 20,237
instructions and 6,050 page fetches (`EXPLAIN ANALYZE`'s count for the run); by nested loops only, 30,108 and 18,122. With `posts_author`, an index nested
loop: 361 instructions and 349 fetches. The followers of user 1 and their posts (19,980 rows) before `ANALYZE`: the
planner guesses 5 followers, finds 999, and its index nested loop costs 181,830 instructions and 169,895 fetches;
after `ANALYZE` (`follows.dst`: 998 distinct values, value 1 in 999 rows) it estimates 999, picks a hash join, and
takes 138,895 instructions and 12,093 fetches. The same user named through `users` (`f.dst = u.id AND u.id = 1`):
the planner estimates 3 followers, not 999, and picks the index nested loop again (35,134 instructions, 26,826
fetches against 48,900 and 12,100 when the query says `f.dst = 1`): platodb does not carry `u.id = 1` over to
`f.dst`. Every follow with the posts of its user (24,180 rows): 2,998 pairs hashed in one batch with 4 MiB; with
16 KiB, the planner switches to the covering index; forced to hash, 8 batches, 17 pages written and 10 read, the
same sums. Native and wasm32-wasip2 print the same 133 lines. sqllogictest: chapter 14's counts unchanged, and
`select5.test` 704 of 704 statements and 732 of 732 queries. The conformance suite: 31 files, 490 cases, all pass,
the same transcript on both builds. SQLite: 10,167 VM steps for user 42's timeline without the index, 227 with it.

## Results

`results/raw/ch15-*`: `ch15-run-mac.txt` (run.sh with SQLite), `ch15-build-mac.txt` (fmt, clippy on four targets,
the tests, the round trip, the joins test), `ch15-verdicts-mac.txt` (chapter 11's verdicts on this build, native
and wasm identical), `ch15-earlier-mac.txt` (the earlier chapters' `run.sh` on this build), `ch15-pg-db15pg.txt`
(`pg.sql` on PostgreSQL 19.0).

Tests that read other chapters' folders: `run.sh` and `run.ps1` read `../ch14-indexes/posts.sql` and run the users
app of `platodb/platodb/examples/users.rs` (chapter 13's); the verdicts rerun uses `code/ch09-bytecode/*.pasm` as
chapter 11 does. No new Rust test reads another chapter's folder; the earlier ones still do
(`platodb-vm/tests/roundtrip.rs` reads `ch09-bytecode`, `ch10-semantics` and `ch12-catalog`,
`platodb-vm/tests/verifier.rs` `ch09-bytecode` and `ch10-semantics`, `platodb-cli/tests/vm.rs` and `stored.rs`
`ch09-bytecode`), and `platodb-vm/tests/roundtrip.rs` now also reads the new `conformance/vm/hash.pasm`.
