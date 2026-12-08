# Chapter 16: Documents

The chapter gives platodb **documents**. A new value type, `json` (`jsonb` is another name for it), holds a JSON
document in a binary encoding (`platodb-format/src/json.rs`, spec 3.3): a tag per value, an offset table before
every array and object, object keys sorted by their bytes, a repeated key kept once with its last value.
**`CREATE COLLECTION name`** makes a table `(id int, doc json NOT NULL, PRIMARY KEY (id))`: one key per document,
the whole document as its value. The **SQL/JSON path language** (`platodb-vm/src/jsonpath.rs`, spec 11.11: lax
and strict modes, members, `[*]`, `[i to j]`, `last`, `.*`, filters with `== != < <= > >=`, `&& || !`,
`exists`) is evaluated by four new instructions over a new kind of cursor, the **item cursor**
(`.items cN 'path'`): `json_path` (0x68), `json_one` (0x69), `json_scalar` (0x6a) and `json_wrap` (0x6b).
`JSON_VALUE`, `JSON_QUERY`, `JSON_EXISTS` (with `RETURNING`, the wrappers, `ON EMPTY` and `ON ERROR`) and
`JSON_TABLE` (always the innermost loop of a join) compile to them (`platodb-sql/src/json.rs`). A **path index**,
`CREATE INDEX name ON t (JSON_VALUE(doc, 'path' [RETURNING type]))`, is chapter 14's secondary index whose term is a
virtual column of the table; the binder replaces a matching `JSON_VALUE` call by that column, so chapter 15's
planner seeks it with no change. `ANALYZE` covers the virtual columns. `platodb check` recomputes every path
index's entries.

New on the command line: `platodb sql` and `EXPLAIN ANALYZE` print the **items from paths** a run's `json_path`
instructions found. The conformance suite gains `sql/json.sql` (59 statements) and `vm/json.pasm` (17 programs),
and new vectors in `format/keys.txt` and `format/rows.txt`: 33 files, 568 cases. The SQL round trip
(`platodb-sql/tests/roundtrip.rs`) gains 5,000 SQL/JSON statements printed and parsed back and 10,000 damaged ones.

Files here: `run.sh`/`run.ps1` (the chapter's story), `build.sh`/`build.ps1` (all tests), `pg.sql` (the same
documents in PostgreSQL 19). The profiles come from `platodb/platodb/examples/profiles.rs`: 100,000 profiles from
SplitMix64 with seed 16, sent as JSON text, 1,000 to an `INSERT`; it can also write the same documents as SQL for
SQLite (`jsonb('...')`) and as a TSV for PostgreSQL's `\copy`.

**Machine:** your own, any OS. No timings: every number printed is a count. `pg.sql` ran on a small lab VM with
PostgreSQL 19 (any PostgreSQL 19 will do).

## Run it

```
$ ./build.sh        # all tests (Windows: .\build.ps1)
$ ./run.sh          # the story, native and wasm32-wasip2 (Windows: .\run.ps1)
```

With `SQLITE3=/path/to/sqlite3` set, `run.sh` also loads the same profiles into SQLite as JSONB and prints its plans
and VM steps, with and without an index on each path (3.54.1 was used for the book). With wasmtime on the PATH it
runs the whole story on the wasm32-wasip2 build too, and compares the two outputs and the documents written.

By hand, from `code/platodb` after `cargo build --release` (`P=target/release/platodb`):

```
$ $P sql t.db "SELECT CAST(JSON '{\"name\": \"Ada\", \"age\": 36, \"tags\": [\"go\"]}' AS bytes)"
$ $P sql t.db "SELECT JSON '{\"b\": 1, \"a\": [true, null, 1e2, \"x\"], \"b\": 2}'"
$ $P debug key "json'{\"a\":1}'"
$ $P sql t.db "CREATE COLLECTION profiles"
$ $P catalog t.db
$ cargo run --release --example profiles -- p.db 100000 p-sqlite.sql profiles-pg.tsv
$ H="SELECT JSON_VALUE(doc, '\$.name') FROM profiles WHERE JSON_VALUE(doc, '\$.handle') = 'raan4242'"
$ PLATODB_PAGES=1 $P sql p.db "$H"
$ $P sql p.db "EXPLAIN $H"
$ $P sql p.db "CREATE INDEX profiles_handle ON profiles (JSON_VALUE(doc, '\$.handle'))"
$ PLATODB_PAGES=1 $P sql p.db "$H"
$ $P sql p.db "SELECT p.id, jt.kind FROM profiles p, JSON_TABLE(p.doc, '\$.links[*]' COLUMNS (kind text)) jt WHERE p.id < 4"
$ $P check p.db
$ cargo run --release -p platodb-conformance -- --sql conformance/sql/json.sql
$ cargo run --release -p platodb-conformance -- --vm conformance/vm/json.pasm
$ cargo test --release -p platodb-sql --test roundtrip -- --nocapture
$ psql -X -a -f ../ch16-documents/pg.sql      # in the folder that holds profiles-pg.tsv
```

PowerShell: `$env:PLATODB_PAGES = '1'` before the command instead of the `NAME=value` prefix (remove it afterwards
with `Remove-Item env:PLATODB_PAGES`), and single quotes doubled inside single-quoted strings, as `run.ps1` writes
them.

## What you should see

The load: 100,000 profiles in 100 `INSERT` statements, 500,300 instructions; 21,537,131 bytes of JSON text become
22,007,063 bytes of platodb's encoding, in 5,891 pages of 4 KiB. The 42 characters of `{"name": "Ada", "age": 36,
"tags": ["go"]}` encode as 45 bytes, keys sorted (`results/raw/ch16-extras-mac.txt`). The lookup of handle
`raan4242` with no index: a scan, 900,010 instructions, 317,661 page fetches, 100,001 items from paths. With the
path index `profiles_handle`: 22 instructions and 31 page fetches. The count of profiles in Tartu (1,002): 901,012
instructions with no index, 5,022 and 2,045 page fetches with the covering index `profiles_city`. After `ANALYZE`
the city path has 6,257 NULLs, 8 distinct values and two common ones (Pune 28,136, Lisbon 18,758), and Tartu is
estimated at 7,808 rows. The kinds of the 150,071 links through `JSON_TABLE`: 2,901,173 instructions, 300,142
items. `JSON_EXISTS` with a filter finds 31,574 profiles with a mastodon link. An `UPDATE` of profile 4242 makes 5
changes and `platodb check` finds both indexes in step. The join of every profile's city with the table `cities`:
a hash join, 2,300,135 instructions. Shredded into `people` and `links`: 849 and 1,903 pages; the Tartu count over
`people` takes 501,013 instructions, the kinds over `links` 1,950,934. Native and wasm32-wasip2 print the same 147
lines and write the same documents. The conformance suite: 33 files, 568 cases, all pass, the same transcript
(2,590 lines) on both builds. SQLite: 15,931,981 bytes of JSONB in 4,265 pages; 400,012 VM steps for the handle
without an index, 15 with one; `json_extract(doc, '$.city')` does not use an index made on `doc ->> '$.city'`.

## Results

`results/raw/ch16-*`: `ch16-run-mac.txt` (run.sh with SQLite), `ch16-build-mac.txt` (fmt, clippy on four targets,
the tests, the round trip, the suite), `ch16-verdicts-mac.txt` (chapter 11's verdicts on this build, native and
wasm identical), `ch16-earlier-mac.txt` (the earlier chapters' `run.sh` on this build), `ch16-extras-mac.txt` (the
commands above that are not in run.sh, and which spellings of a path use a path index), `ch16-pg-db16pg.txt`
(`pg.sql` on PostgreSQL 19.0).

Tests that read other chapters' folders: `run.sh` and `run.ps1` read none (the profiles example lives in
`platodb/platodb/examples/`); the verdicts rerun uses `code/ch09-bytecode/*.pasm` as chapter 11 does. No new Rust
test reads another chapter's folder; the earlier ones still do (`platodb-vm/tests/roundtrip.rs` reads
`ch09-bytecode`, `ch10-semantics` and `ch12-catalog`, `platodb-vm/tests/verifier.rs` `ch09-bytecode` and
`ch10-semantics`, `platodb-cli/tests/vm.rs` and `stored.rs` `ch09-bytecode`), and `platodb-vm/tests/roundtrip.rs`
now also reads the new `conformance/vm/json.pasm`.
