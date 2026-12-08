# Chapter 18: One transaction, three models

The chapter puts the book's models to work together on one file. The **social example**
(`platodb/platodb/examples/social.rs`) writes the whole app into `social.db`: 100,000 users and 249,840 posts
(tables, with the index `posts_author`), 548,601 follows made the edges of the graph `social`, 100,000 profiles (a
collection of JSON documents) and 10,000 sessions (the key-value spaces `sessions` and `user_sessions`), all from
SplitMix64 with seed 18. It can also write the same rows as SQL for SQLite and as TSV for PostgreSQL.

Two changes to platodb make the chapter's two claims true:

- **The planner plans walks** (`platodb-sql/src/plan.rs`, `graph.rs`, `query.rs`; spec 13.4.6). In chapter 17 a
  `GRAPH_TABLE` was always the innermost loop, run again for every row of the tables around it. Now it is one more
  relation of the join, with an estimate from `ANALYZE` (edges per vertex) and two access paths: **driven**, when a
  column of the walk's first or last vertex is equal to a column of a table before it, which seeks that vertex by
  its key; or **on its own**. The signature query (people my friends follow who live in my city and posted this
  week, with their bio) becomes one statement whose plan is a seek, a walk driven by it, then seeks, an index
  search and a document read per friend of a friend.
- **Requests of several front ends link into one program** (`platodb-vm/src/link.rs`; spec 13.4.7, 12.6).
  `Database::prepare_transaction(sources)` compiles SQL statements, key-value requests, assembly or stored
  programs each as `prepare` would, then links them: one `begin`, each part's code after the one before it with its
  registers, cursors and constants moved up, one `halt`. The verifier checks the result as a whole. A row, an edge,
  a document and a session are then written together or not at all. On the command line: `platodb txn FILE
  [explain]`, one request a line on standard input (`sql STATEMENT` or a key-value request); in the conformance
  scripts, `txn REQUEST ; REQUEST ...` and `explain txn ...`.

Also new: `platodb debug xcrash` (`platodb-cli/src/xcrash.rs`), chapter 14's kill -9 loop with transactions that
write a user, two follows, a profile and a session both ways, `platodb check` after each kill; the example
`snapshot.rs`, two connections on one file, one statement against two round trips; `platodb/tests/crossmodel.rs`;
and the conformance cases `sql/crossmodel.sql` (25 statements) and `kv/txn.kv` (27 commands): 37 files, 686 cases.

One plan of chapter 17 changes: the case in `conformance/sql/graph.sql` that joins `users` with a `GRAPH_TABLE`
(`g.a = u.id`) now seeks the walk's start by its key instead of scanning every user for each row; its rows are the
same, and `graph.expected` has the two new plan lines. Chapter 15's rule that a table's join column stands on the
left of `=` is kept for tables (so chapter 15's plans do not move); for a walk either side drives it.

Files here: `run.sh`/`run.ps1` (the chapter's story), `build.sh`/`build.ps1` (all tests), `signature.sql` (the signature
query) and `joins.sql` (the same rows from joins of `follows`), `signup.txt` and
`signup-again.txt` (a sign-up of five requests, and one whose third request fails), `sqlite.sql` (the same query,
sign-up and snapshots in SQLite), `pg.sql` (the same in PostgreSQL 19).

**Machine:** your own, any OS. No timings: every number printed is a count. `pg.sql` ran on a small lab VM with
PostgreSQL 19 (any PostgreSQL 19 will do). The kill loop and the snapshot example run on the native build only:
the first needs to start and kill processes, the second two connections to one file, and WASI has no file locks
(spec 12.5).

## Run it

```
$ ./build.sh        # all tests (Windows: .\build.ps1)
$ ./run.sh          # the story, native and wasm32-wasip2 (Windows: .\run.ps1)
```

With `SQLITE3=/path/to/sqlite3` set, `run.sh` also loads the same rows into SQLite and runs `sqlite.sql` (3.54.1
was used for the book). With wasmtime on the PATH it runs the story's first part on the wasm32-wasip2 build too and
compares the two outputs. `KILLS=N` sets the kill loop's kills (100 by default).

By hand, from `code/platodb` after `cargo build --release` (`P=target/release/platodb`):

```
$ cargo run --release --example social -- s.db 100000 .   # also social-sqlite.sql and five .tsv files
$ $P keyspaces s.db
$ S=$(cat ../ch18-cross-model/signature.sql)
$ $P sql s.db "EXPLAIN QUERY PLAN $S"
$ PLATODB_PAGES=1 $P sql s.db "$S"
$ $P sql s.db "EXPLAIN ANALYZE $S"
$ $P sql s.db "EXPLAIN $S" > sig.pasm && $P verify sig.pasm && $P run s.db sig.pasm
$ $P txn s.db explain < ../ch18-cross-model/signup.txt
$ $P txn s.db < ../ch18-cross-model/signup.txt
$ $P txn s.db < ../ch18-cross-model/signup-again.txt     # 23505, and nothing written
$ $P check s.db
$ $P debug xcrash x.db kills=20 seed=18                  # makes x.db; it must not exist
$ cargo run --release --example snapshot -- s.db
$ cargo run --release -p platodb-conformance -- --sql conformance/sql/crossmodel.sql
$ cargo test --release -p platodb --test crossmodel -- --nocapture
$ psql -X -a -d g -f ../ch18-cross-model/pg.sql   # in the folder of the .tsv files, database g
```

PowerShell: `$env:PLATODB_PAGES = '1'` before the command instead of the `NAME=value` prefix (remove it afterwards
with `Remove-Item env:PLATODB_PAGES`), `Get-Content signup.txt | & $P txn s.db` instead of `<`, and single quotes
doubled inside single-quoted strings, as `run.ps1` writes them. `run.ps1` skips the last part of `sqlite.sql` (its
`.shell` lines use sh syntax).

## What you should see

The load: 100,000 users, 548,601 follows, 249,840 posts, 100,000 profiles and 10,000 sessions; `CREATE GRAPH`
fills `follows_dst` with 548,601 entries; `platodb check` counts 1,816,908 keys in 14,251 pages, ten keyspaces.
The signature query for user 4242 gives three rows (Suis, Elub, Zura) in 1,423 instructions, 1,439 page fetches,
83 edges expanded; its plan is a seek of 4242, the walk driven by it (10 friends, 73 friends of friends), then a
seek per user filtered by city (5), the posts of the week (5) and the profiles (5). Its program, saved from
`EXPLAIN`, is 216 lines; the verifier accepts it (127 instructions, five loops) and `platodb run` gives the same
three rows. With `expand`'s reference program, the same rows in 2,027 instructions. The same rows from two joins
of `follows`, 1,554 instructions. The sign-up is one program of 38 instructions over six cursors: 6 changes. The
second sign-up fails with 23505 at instruction 28 and the counts do not move. Native and wasm32-wasip2 print the
same 312 lines and write the same SQLite data.

The kill loop: 100 kills, 3,336 transactions (476 failed on purpose), `platodb check` clean after each, every
reported transaction with all five of its writes and every failed one with none. The snapshot example: a run that
took its first row before another connection renamed user 23740 gives its other four rows from before the rename;
two round trips with a rename back in between pair the name 'Sue' with the bio of 'Suis'. The conformance suite:
37 files, 686 cases, all pass, the same transcript (3,147 lines) on both builds.

SQLite gives the same three rows from a recursive CTE, its plan scanning `users` (1,816,831 VM steps). A sign-up in
one transaction there whose third statement fails, followed by `COMMIT`, commits the other three: SQLite undoes
the failed statement, not the transaction. In PostgreSQL 19.0, the same: three rows (636 shared buffer hits); the
failed statement aborts the transaction and `COMMIT` answers `ROLLBACK`; READ COMMITTED gives each statement its
own snapshot, REPEATABLE READ one per transaction.

## Results

`results/raw/ch18-*`: `ch18-run-mac.txt` (run.sh with SQLite and wasmtime), `ch18-build-mac.txt` (fmt, clippy on
four targets, the tests), `ch18-verdicts-mac.txt` (chapter 11's verdicts on this build, native and wasm identical),
`ch18-earlier-mac.txt` (the earlier chapters' `run.sh` on this build), `ch18-extras-mac.txt` (the signature query
on the chapter 17 build, the kill loop with other seeds, and commands not in run.sh), `ch18-pg-db18pg.txt`
(`pg.sql` on PostgreSQL 19.0).

Tests that read other chapters' folders: `run.sh` and `run.ps1` read none (the examples live in
`platodb/platodb/examples/`); the verdicts rerun uses `code/ch09-bytecode/*.pasm` as chapter 11 does. No new Rust
test reads another chapter's folder; the earlier ones still do (`platodb-vm/tests/roundtrip.rs` reads
`ch09-bytecode`, `ch10-semantics` and `ch12-catalog`, `platodb-vm/tests/verifier.rs` `ch09-bytecode` and
`ch10-semantics`, `platodb-cli/tests/vm.rs` and `stored.rs` `ch09-bytecode`).
