# Chapter 19: Adaptive layout: rows become columns

The chapter gives a table a **column copy** beside its rows, in the same file. The copy is a keyspace named
`TABLE_columns` (catalog definition `COLUMNS OF TABLE`; spec 5.7): the table's rows in groups of up to 1,024 by
appends (a group split above 2,048, removed when empty), each group a header (row count; per column the NULL count,
the smallest and the largest value: the zone map) and one **chunk** per column, under keys `(part, first key)`.
A chunk (`platodb-format/src/chunk.rs`; spec 3.4) is the encoding number, the row and NULL counts, a validity
bitmap when there are NULLs and the body: plain, dictionary, run-length, frame of reference or delta, numbers
bit-packed lowest bit first. The writer tries every encoding that applies and keeps the smallest, the lower number
on a tie, so every build writes the same bytes.

What changed in platodb:

- **Layouts** (`platodb-sql`, `platodb/src/lib.rs`; spec 13.4.8): `CREATE TABLE ... WITH (layout = auto | rows |
  columnar)`, `ALTER TABLE t SET (layout = ...)`. Every writing statement on a table with a copy writes the copy
  too, in the same program, with `col_put` and `col_delete`.
- **Fifteen instructions** (0x74 to 0x89, `platodb-vm/src/colscan.rs`; spec 2.3.4, 8.2.15, 9.4): a column cursor
  (mode `columns`) stands on a group; `sel_eq/lt/le/gt/ge` filter its rows in one dispatch, asking the zone map
  first; `sel_count`, `col_count`, `col_sum`, `col_min`, `col_max` fold the selected rows into a register;
  `row_first`, `row_next`, `col` hand them to ordinary code; `col_put`, `col_delete` write. Fuel is charged per
  value looked at. The verifier knows a cursor "on a row" and rejects a program that writes a copy and scans it
  (42P13).
- **Column scans** (`platodb-sql/src/query.rs`): for a query of one table with a copy, the planner prices a scan of
  the copy (per group 2, plus 2 per column read) against the row plans and takes the cheaper. Conditions `column op
  constant` become batch filters; an aggregate without `GROUP BY` whose filters and arguments all fit folds per
  group; anything else runs a row loop inside the group loop. The rule that replaces a reference program: the same
  rows, changes and errors as the row plan (spec 9.4), checked by running every SQL case of the suite a second time
  on copies.
- **The layout policy** (`platodb/src/lib.rs`): for an `auto` table, per connection and in memory, the third
  whole-table scan (more scans than writes, at least 2,048 rows by `ANALYZE`) builds the copy; the eighth write
  (more than 4 per scan) drops it. A notice says so. `PLATODB_COLUMNS=off` turns off column scans and the policy.
- **`platodb columns FILE TABLE`** (`platodb-cli/src/columns.rs`): the table's size and the copy's, and per column
  its bytes and how many chunks use each encoding. `platodb check` compares the copy with the rows.
- **`platodb debug sqlcrash ... layout=columnar`**: chapter 14's kill -9 loop on a table with a copy.
- The example **`lineitem`** (`platodb/platodb/examples/lineitem.rs`): a table shaped like TPC-H's lineitem, 16
  columns, 599,749 lines of 150,000 orders from seed 19, for two questions derived from TPC-H's Q1 and Q6. With an
  output folder it also writes `lineitem.tsv` for the other databases. Derived from TPC-H and as such not
  comparable to published TPC-H results.

Files here: `run.sh`/`run.ps1` (the chapter's story), `build.sh`/`build.ps1` (all tests), `analytics.sql` (four
questions about many posts and one about one post), `policy.sql` (four scans of users, nine updates, one scan, in
one session), `tpch.sql` (Q1 and Q6), `sqlite-load.sql` and `sqlite.sql` (the same questions in SQLite),
`duckdb.sql` (the same in DuckDB, with the encodings it chose), `pg.sql` (the same in PostgreSQL 19).

**Machine:** your own, any OS. No timings: every number printed is a count. The kill loop runs on the native build
only (it starts and kills processes).

## Run it

```
$ ./build.sh        # all tests (Windows: .\build.ps1)
$ ./run.sh          # the story, native and wasm32-wasip2 (Windows: .\run.ps1)
```

With wasmtime on the PATH, `run.sh` runs the whole story on the wasm32-wasip2 build too and compares the two
outputs byte for byte. With `SQLITE3=/path/to/sqlite3` it runs `sqlite.sql` (3.54.1 was used for the book); with
`DUCKDB=/path/to/duckdb` it runs `duckdb.sql` (2.0.1; from https://install.duckdb.org/v2.0.1/, e.g.
`duckdb-cli-linux-amd64.tar.gz`). `KILLS=N` sets the kill loop's kills (100 by default), `WORK=DIR` the folder for
the files (`work/` here by default).

By hand, from `code/platodb` after `cargo build --release` (`P=target/release/platodb`):

```
$ cargo run --release --example social -- s.db 100000 .
$ Q="SELECT count(*), sum(author) FROM posts WHERE at >= TIMESTAMP '2026-12-07 00:00:00'"
$ PLATODB_PAGES=1 $P sql s.db "$Q"                      # on the rows
$ $P sql s.db "ALTER TABLE posts SET (layout = columnar)"
$ $P columns s.db posts
$ $P sql s.db "EXPLAIN QUERY PLAN $Q"
$ PLATODB_PAGES=1 $P sql s.db "$Q"                      # on the copy
$ PLATODB_COLUMNS=off PLATODB_PAGES=1 $P sql s.db "$Q"  # on the rows again
$ $P sql s.db "EXPLAIN ANALYZE $Q"
$ $P sql s.db "EXPLAIN $Q" > count.pasm && $P verify count.pasm && $P run s.db count.pasm
$ PLATODB_PAGES=1 $P sql s.db < ../ch19-columns/policy.sql
$ $P check s.db
$ cargo run --release --example lineitem -- l.db 150000 .
$ $P sql l.db "ALTER TABLE lineitem SET (layout = columnar)" && $P columns l.db lineitem
$ $P debug sqlcrash c.db kills=20 seed=19 layout=columnar   # makes c.db; it must not exist
$ cargo run --release -p platodb-conformance -- --sql conformance/sql/columns.sql
$ cargo test --release -p platodb --test columns -- --nocapture
```

PowerShell: `$env:PLATODB_PAGES = '1'` before the command instead of the `NAME=value` prefix (remove it afterwards
with `Remove-Item env:PLATODB_PAGES`), `Get-Content policy.sql | & $P sql s.db` instead of `<`, and single quotes
doubled inside single-quoted strings, as `run.ps1` writes them. `run.ps1` runs the story on the native build and the
suite on both builds.

## What you should see

The posts on rows: 249,841 posts (after one insert, 7 WAL frames), 2,138 pages. The sum of this week's authors on
the rows: `(83153, 4162613101)`, 1,748,134 instructions, 755,983 page fetches. `ALTER` builds `posts_columns`,
249,841 rows in 244 groups, 752 pages: `id` delta, `author` delta (one group run-length), `at` dictionary (three
groups frame of reference), `text` dictionary. The same sum on the copy: 988 instructions, 3,676 page fetches, 244
groups, 488 chunks read; `count.pasm` verifies (16 instructions, bound: none) and gives the same row. `author >=
90000` on the copy: 242 filters answered by zone maps, 27 chunks read. A second insert, with the copy: 11 WAL
frames. The policy: the third scan of `users` builds its copy (100,000 rows in 98 groups) and a count drops from
509,011 instructions and 302,329 page fetches to 304 and 1,151; the eighth update drops the copy. `platodb check`:
the copy is in step with the rows. lineitem: 599,749 lines, 20,319 pages as rows and 12,356 as a copy; Q6 on the
copy in 95,403 instructions instead of 5,459,808, the same revenue (11496620.141800048); Q1 still sorts 591,504
pairs in 16 runs either way. Native and wasm32-wasip2 print the same 214 lines.

The kill loop: 100 kills, every reported statement present, the table, 2 indexes and the copy in step after each
kill; about 4,462 rows in 7 groups at the end (the statement count depends on when the kills land). The
conformance suite: 39 files, 727 cases, all pass, the same transcript (3,315 lines) on both builds.

SQLite gives the same answers on rows (VM steps: 998,991 for the sum, 33,740,358 for Q1); its Q1 float sums differ
in the last digits, because its `sum()` uses Kahan-Babushka-Neumaier summation. DuckDB gives the same answers; it
stores the posts in 3 row groups, `id`, `author` and `at` in BitPacking and `text` in DICT_FSST; its float sums
depend on its threads.

## Results

`results/raw/ch19-*`: `ch19-run-mac.txt` (run.sh with SQLite, DuckDB and wasmtime), `ch19-build-mac.txt` (fmt,
clippy on four targets, the tests), `ch19-verdicts-mac.txt` (chapter 11's verdicts on this build, native and wasm
identical), `ch19-earlier-mac.txt` (the earlier chapters' `run.sh` on this build), `ch19-extras-mac.txt` (DuckDB's
float sums with and without threads, platodb's on the copy and on the rows, SQLite's, and `EXPLAIN ANALYZE` of a
folded scan).

Tests that read other chapters' folders: `run.sh` and `run.ps1` read none (the examples live in
`platodb/platodb/examples/`); the verdicts rerun uses `code/ch09-bytecode/*.pasm` as chapter 11 does. No new Rust
test reads another chapter's folder; the earlier ones still do (`platodb-vm/tests/roundtrip.rs` reads
`ch09-bytecode`, `ch10-semantics` and `ch12-catalog`, `platodb-vm/tests/verifier.rs` `ch09-bytecode` and
`ch10-semantics`, `platodb-cli/tests/vm.rs` and `stored.rs` `ch09-bytecode`).
