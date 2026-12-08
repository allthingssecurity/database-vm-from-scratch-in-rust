# Chapter 17: Graphs

The chapter gives platodb **property graphs** (SQL/PGQ, ISO/IEC 9075-16:2023) over tables that already exist.
`CREATE PROPERTY GRAPH g VERTEX TABLES (...) EDGE TABLES (... SOURCE KEY (c) REFERENCES t (k) DESTINATION KEY (c)
REFERENCES t (k))` and its short form `CREATE GRAPH g EDGE follows FROM users TO users` store a definition, as a row
of the ordinary table `platodb_graph`, and make the index each edge direction lacks: for `follows (src, dst, since,
PRIMARY KEY (src, dst))` that is `follows_dst`, so the edges of a vertex are one run of keys both ways (spec 5.6).
A new instruction, the intrinsic **`expand cs, ce, r`** (0x71, spec 9.3), copies every pair of keyspace cursor ce
whose key starts with the key of r into sorter cs; its reference program is nine core instructions and the
conformance suite runs every program both ways. **`GRAPH_TABLE (g MATCH pattern [WHERE e] COLUMNS (...))`** in
`FROM` compiles a path pattern (`(a)-[e IS follows]->(b)`, `<-[...]-`, `->`, `<-`) into one loop per edge, and a
quantified edge `{n}`, `{n,m}` or `{,m}` into m nested loops that collect the walks' ends in a sorter
(`platodb-sql/src/graph.rs`, spec 13.4.5). Quantifiers with no upper bound are refused (0A000): every walk is
bounded by the program's shape, and fuel (chapter 11) charges one step per edge expanded.

New on the command line: `platodb sql` and `EXPLAIN ANALYZE` print the **edges expanded**. The conformance suite
gains `sql/graph.sql` (56 statements) and `vm/graph.pasm` (10 programs), and every `vm/*.pasm` program now also
runs as its reference program: 35 files, 634 cases. The SQL round trip gains 5,000 graph statements printed and
parsed back and 10,000 damaged ones. `platodb/tests/graphs.rs` compares ten patterns with the joins they stand for,
on three random graphs, with and without the reference program and with a sort memory small enough to spill.

The chapter also carries a fix from chapter 16's Linux run: `Gen::konst` (`platodb-sql/src/codegen.rs`) found a
constant's pool slot by re-encoding every constant before it, quadratic in a statement's constants; it now keeps
a hash map from encoding to slot, with the same slots in the same order, so every program is byte-identical
(`results/raw/warstories-ch17.md`).

Files here: `run.sh`/`run.ps1` (the chapter's story), `build.sh`/`build.ps1` (all tests), `pg.sql` (the same
questions in PostgreSQL 19), `chase.pasm` (a walk with no bound, written in assembly, which the verifier rejects).
The graph comes from `platodb/platodb/examples/follows.rs`: 100,000 users and 550,068 follows from SplitMix64 with
seed 17, each user following up to eleven others, a quarter of the follows going to the hundred first users (the
app's celebrities), 1,000 rows to an `INSERT`; it can also write the same rows as SQL for SQLite and as two TSV
files for PostgreSQL's `\copy`.

**Machine:** your own, any OS. No timings: every number printed is a count. `pg.sql` ran on a small lab VM with
PostgreSQL 19 (any PostgreSQL 19 will do).

## Run it

```
$ ./build.sh        # all tests (Windows: .\build.ps1)
$ ./run.sh          # the story, native and wasm32-wasip2 (Windows: .\run.ps1)
```

With `SQLITE3=/path/to/sqlite3` set, `run.sh` also loads the same graph into SQLite (`follows` as a `WITHOUT ROWID`
table) and prints its plans and VM steps for the same walks as recursive CTEs (3.54.1 was used for the book). With
wasmtime on the PATH it runs the whole story on the wasm32-wasip2 build too, and compares the two outputs and the
follows written.

By hand, from `code/platodb` after `cargo build --release` (`P=target/release/platodb`):

```
$ $P debug key 4242 34                      # an edge's key: the prefix of 4242, then 34
$ cargo run --release --example follows -- f.db 100000 f-sqlite.sql users-pg.tsv follows-pg.tsv
$ $P sql f.db "CREATE GRAPH social EDGE follows FROM users TO users"
$ $P sql f.db "SELECT definition FROM platodb_graph"
$ $P check f.db
$ H="SELECT * FROM GRAPH_TABLE (social MATCH (a WHERE a.id = 4242)-[e]->(b) COLUMNS (b.id, b.name, e.since))"
$ $P sql f.db "EXPLAIN QUERY PLAN $H"
$ PLATODB_PAGES=1 $P sql f.db "$H"
$ PLATODB_REFERENCE=1 $P sql f.db "EXPLAIN $H"   # expand replaced by its reference program
$ $P sql f.db "SELECT count(*) FROM GRAPH_TABLE (social MATCH (a WHERE a.id = 4242)->{1,3}(b) COLUMNS (b.id))"
$ PLATODB_FUEL=100000 $P sql f.db "SELECT count(*) FROM GRAPH_TABLE (social MATCH (a WHERE a.id = 4242)->{1,6}(b) COLUMNS (b.id))"
$ $P verify ../ch17-graph/chase.pasm
$ cargo run --release -p platodb-conformance -- --sql conformance/sql/graph.sql
$ cargo run --release -p platodb-conformance -- --vm conformance/vm/graph.pasm
$ cargo test --release -p platodb --test graphs
$ cargo test --release -p platodb-sql --test roundtrip -- --nocapture
$ psql -X -a -f ../ch17-graph/pg.sql      # in the folder that holds users-pg.tsv and follows-pg.tsv
```

PowerShell: `$env:PLATODB_PAGES = '1'` before the command instead of the `NAME=value` prefix (remove it afterwards
with `Remove-Item env:PLATODB_PAGES`), and single quotes doubled inside single-quoted strings, as `run.ps1` writes
them.

## What you should see

The load: 100,000 users (700,300 instructions) and 550,068 follows (3,302,061 instructions), 650,070 keys in 3,521
pages. `CREATE GRAPH social` stores its long form in `platodb_graph` and fills `follows_dst` with 550,068 entries.
User 4242 follows five users: as chapter 15's join, 90 instructions and 74 page fetches; as a pattern, 87
instructions, 115 page fetches and 5 edges expanded, and 122 instructions with `expand` run as its reference
program, the same five rows. User 7, a celebrity, has 1,325 followers, found backwards through `follows_dst` (5,316
instructions). Friends of friends: 19 walks of two hops (118 instructions; the join of `follows` with itself, 165),
19 distinct users. Walks of one to three hops: 126 (1,200 instructions, 126 edges expanded), 121 distinct users.
Walks of one to six hops: 19,645 (183,953 instructions, 77,098 page fetches); with a fuel of 100,000 the run stops
with 54000. `{1,}` is refused with 0A000, and `chase.pasm` with 42P13; run with the verifier off and a fuel of 2,000,
it fails with 54000 at its `expand`. Native and wasm32-wasip2 print the same 230 lines and write the same follows.
The conformance suite: 35 files, 634 cases, all pass, the same transcript (2,901 lines) on both builds. SQLite
gives the same counts as recursive CTEs (43 VM steps for one hop, 3,161 for the walks of one to three hops, 485,781
for one to six); `UNION ALL` with no bound runs until a `LIMIT` of 1,000,000 stops it, and `UNION` reaches 98,318
users. PostgreSQL 19.0 has no SQL/PGQ (syntax errors at `PROPERTY` and `MATCH`); its recursive CTEs give the same
counts, and its `CYCLE` clause finds 19,124 paths of one to six hops.

## Results

`results/raw/ch17-*`: `ch17-run-mac.txt` (run.sh with SQLite), `ch17-build-mac.txt` (fmt, clippy on four targets,
the tests, the round trip, the suite), `ch17-verdicts-mac.txt` (chapter 11's verdicts on this build, native and
wasm identical), `ch17-earlier-mac.txt` (the earlier chapters' `run.sh` on this build, with and without the konst
fix, identical), `ch17-extras-mac.txt` (the key bytes of a few edges, the one hop as a three-table join, walks of exactly two and three
hops, and some refusals), `ch17-pg-db17pg.txt` (`pg.sql` on PostgreSQL
19.0).

Tests that read other chapters' folders: `run.sh` and `run.ps1` read none (the follows example lives in
`platodb/platodb/examples/`); the verdicts rerun uses `code/ch09-bytecode/*.pasm` as chapter 11 does. No new Rust
test reads another chapter's folder; the earlier ones still do (`platodb-vm/tests/roundtrip.rs` reads
`ch09-bytecode`, `ch10-semantics` and `ch12-catalog`, `platodb-vm/tests/verifier.rs` `ch09-bytecode` and
`ch10-semantics`, `platodb-cli/tests/vm.rs` and `stored.rs` `ch09-bytecode`), and `platodb-vm/tests/roundtrip.rs`
now also reads the new `conformance/vm/graph.pasm`.
