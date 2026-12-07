# Chapter 13: From SQL text to bytecode

The chapter gives platodb its SQL front end, the new crate `platodb-sql`: a **lexer** (`lexer.rs`, text to
tokens), a recursive-descent **parser** with Pratt expressions (`parser.rs`, `ast.rs`, binding powers after
PostgreSQL's precedence table), a **binder** (`bind.rs`, names from the catalog, types, literals read at compile
time), table definitions (`table.rs`) and a **code generator** (`codegen.rs`, `lib.rs`) that writes verified
programs for `CREATE TABLE` (a host operation), `INSERT ... VALUES`, `SELECT` on one table (a scan, or one
`seek_eq` when `WHERE` gives the primary key) and `EXPLAIN`. Errors have PostgreSQL's SQLSTATEs and messages and a
psql-style caret. Programs may declare their result columns (section 6 of the program format, `.result`, checked
against every `emit` by the verifier), and `Statement::step` now stops at each row: the run waits in the statement
with its cursors parked (`Cursor::park`), and while it waits, other statements get 25001.

New command: `platodb sql FILE [STATEMENTS]` (statements separated by `;`; without them, read from standard input).
The conformance suite gains `sql/*.sql`: 101 statements with their exact output. `platodb-conformance --sql FILE`
prints what one file gives.

Files here: `run.sh`/`run.ps1` (the chapter's story), `build.sh`/`build.ps1` (all tests), `social.sql` (five users
and three queries), `sqlite.sql` (the same queries and errors in SQLite), `pg.sql` (the errors and plans in
PostgreSQL 19). The users app is `platodb/platodb/examples/users.rs`.

**Machine:** your own, any OS. No timings: every number printed is a count. `pg.sql` ran on a small lab VM with
PostgreSQL 19 (any PostgreSQL 19 will do).

## Run it

```
$ ./build.sh        # all tests (Windows: .\build.ps1)
$ ./run.sh          # the story, native and wasm32-wasip2 (Windows: .\run.ps1)
```

With `SQLITE3=/path/to/sqlite3` set, `run.sh` also loads the users app's 1,000 users into SQLite and runs
`sqlite.sql` (3.54.1 was used for the book). With wasmtime on the PATH it compares the native and wasm32-wasip2
builds.

By hand, from `code/platodb` after `cargo build --release` (`P=target/release/platodb`):

```
$ $P init s.db
$ $P sql s.db "CREATE TABLE users (id int PRIMARY KEY, name text, city text, joined timestamp)"
$ $P sql s.db < ../ch13-sql/social.sql
$ $P sql s.db "EXPLAIN SELECT name FROM users WHERE city = 'Pune'"
$ $P sql s.db "SELECT name FORM users"
$ $P catalog s.db
$ cargo run --release --example users app.db users.sql
$ cargo run --release -p platodb-conformance -- --sql conformance/sql/errors.sql
$ cargo test --release -p platodb-sql --test roundtrip -- --nocapture
$ psql -X -a -f ../ch13-sql/pg.sql        # PostgreSQL 19, on a scratch database
```

PowerShell: `Get-Content social.sql | & $P sql s.db` instead of `<`.

## What you should see

`CREATE TABLE` prints `created table users (int) -> (text, text, timestamp)` and the catalog entry keeps the
canonical definition. The five users of `social.sql`: `0 rows, 5 changes, 38 instructions`, then Ada, Alan and
Barbara in Pune (36 instructions). `EXPLAIN` of the Pune query: 12 instructions (SQLite's has 12 too); of a lookup
by `id`: 9 (SQLite's: 10). `SELECT name FORM users` fails with 42601 at `users`, as in PostgreSQL. The users app:
4 parameters and 10 instructions in the `INSERT` program; user 42 is ('Ansu', 'Lisbon') in 10 instructions; 69 users
in Pune who joined from July; rows 1, 2, 3 of a full scan after 6, 10 and 14 instructions; 4,004 for all 1,000. The
Pune scan on 1,000 users: 5,245 platodb instructions, 3,247 SQLite VM steps. The native and wasm32-wasip2 builds print
the same 99 lines and write the same `users.sql`. The conformance suite: 22 files, 294 cases, all pass, transcript of
1,024 lines with CRC32C `d31a05be` on both builds. The round trip: 10,000 statements parse back the same; of 20,000
damaged ones, 2,710 parse, 17,290 are refused, 745 compile, all verified.

## Results

`results/raw/ch13-*`: `ch13-run-mac.txt` (run.sh with SQLite), `ch13-build-mac.txt` (fmt, clippy, 123 tests, the
round trip), `ch13-verdicts-mac.txt` (chapter 11's verdicts on this build: unchanged), `ch13-earlier-mac.txt` (the
earlier chapters' `run.sh` on this build), `ch13-pg-db13pg.txt` (`pg.sql` on PostgreSQL 19.0).

Tests that read other chapters' folders: none new. `run.sh` reads only this folder; the verdicts rerun uses
`code/ch09-bytecode/*.pasm` as chapter 11 does.
