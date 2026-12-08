# Chapter 24: Testing a database

The chapter tests platodb the way serious databases are tested, with checks that need no hand-written answers, and
fixes what they find. Each tool prints its counts and, for any failure, the seed or input that replays it.

What changed in platodb:

- **Random SQL with three oracles** (`platodb-conformance/src/sqlgen.rs`; spec 14.7): random databases (1 to 3
  tables, every type, composite and rowid keys, indexes, column copies, `ANALYZE`) and random queries (joins,
  aggregates, `GROUP BY`, `LIMIT`), checked by **TLP** (the rows of `WHERE p`, `WHERE NOT p` and `WHERE p IS NULL`
  together are the rows without `p`), **NoREC** (`count(*) ... WHERE p` against `p` computed per row) and **LIMIT**
  (a top-N sort against the full sort's first rows). A disagreement is reduced to a small script.
  `platodb-conformance --random-sql N SEED [OUT]`.
- **SQLite and PostgreSQL as oracles** (`examples/versus.rs`): the portable part of the same SQL, statement by
  statement, on platodb, SQLite 3.54.1 (rusqlite 0.43.0, bundled: nothing to install) and, given `pg=CONNINFO`,
  PostgreSQL through `psql`.
- **Fuzzing** (`fuzz/`, cargo-fuzz and libFuzzer, nightly, Linux): five targets, `format`, `program`, `asm`, `file`
  and `sql`, whose checks live in `src/fuzz.rs`; `tests/fuzzed.rs` replays every input kept in `fuzz/regress/` on
  stable. `examples/seeds.rs` makes the seed corpus from the conformance suite.
- **Property tests** (`tests/props.rs`, proptest 1.12): a query gives the same rows, bit for bit, before and after
  `CREATE INDEX`; `ORDER BY` and `GROUP BY` give the same rows with 4,096 bytes of sort memory and with the default.
- **A deterministic simulation** (`src/sim.rs`; `FaultVfs` in `platodb-store/src/vfs.rs` gains a read that fails
  and a read that lies): a bank of accounts on a disk in memory, one fault armed per life, a power cut, recovery,
  `platodb check` and a comparison with a model. `--sim N SEED [FIRST]`.
- **Isolation** (`src/model.rs`): three connections on one file, interleaved by a seed, every answer predicted by a
  model of spec 12. `--txn-model N SEED DIR`. And `examples/elle.rs`: threads appending to lists, a history for
  elle-cli.
- **Fixes**: a covering index no longer gives a non-key float (it lost -0.0; `platodb-sql/src/query.rs`); `GROUP BY
  2` is a position (`query.rs`); an `UPDATE` through a covering index changes its rows (`write.rs`); a checkpoint and
  the WAL's re-chaining check each page they read (`platodb-store/src/wal.rs`); the store's errors carry 58030 and
  XX001 (`error.rs`), and the first error of a statement is the one reported (`platodb/src/lib.rs`); a run-length
  column chunk with a huge run is an error, not an allocation failure (`platodb-format/src/chunk.rs`).
  `conformance/sql/found.sql` (23 cases) and `fuzz/regress/` keep them fixed. `--slt` names the feature of a 0A000
  (`0A000 subqueries`).

Files here: `run.sh`/`run.ps1` (the chapter's story, counts only), `build.sh`/`build.ps1` (all tests), `fuzz.sh`
(the fuzzing campaign, Linux), `slt.sh` (all 622 sqllogictest files; downloads 1.1 GB into `slt/`).

**Machine:** your own, any OS, with Rust 1.100.1 (`code/platodb/rust-toolchain.toml`). No timings: every number
`run.sh` prints is a count. For the comparison with PostgreSQL, a PostgreSQL 19 server and `psql`. For `fuzz.sh`,
Linux with the nightly toolchain and cargo-fuzz 0.13.2 (the chapter used an e2-standard-4 lab VM). For Elle, Java 21
and elle-cli 0.1.11.

## Run it

```
$ ./build.sh                                   # all tests (Windows: .\build.ps1)
$ PG="host=/tmp user=postgres" ./run.sh        # the story (Windows: .\run.ps1)
```

Without `PG` the comparison is with SQLite only. With wasmtime on the PATH, `run.sh` also runs the random SQL on
the wasm32-wasip2 build and compares the transcript bytes.

## More commands

From `code/platodb/`. Other seeds and sizes; any failure prints its seed and a reduced script:

```
target/release/platodb-conformance --random-sql 100000 7 out.txt
target/release/examples/versus 20000 1 pg="host=/tmp user=postgres"
target/release/platodb-conformance --sim 2000 2
target/release/platodb-conformance --sim 1 1 162        # round 162 of seed 1 alone
target/release/platodb-conformance --txn-model 1000 24 /tmp
PROPTEST_CASES=5000 cargo test --release -p platodb-conformance --test props
```

The Elle history (8 threads, 1,000 transactions each, seed 24), checked by elle-cli:

```
cargo run -q --release -p platodb-conformance --example elle -- /tmp 8 1000 24 > history.edn
java -jar elle-cli-0.1.11-standalone.jar -m list-append -f edn -c strict-serializable history.edn
```

The fuzzing, on Linux (each target for FUZZ_SECONDS, default 600, on JOBS processes, default 4; corpora in `work/`):

```
rustup toolchain install nightly --profile minimal
cargo +nightly install cargo-fuzz --version 0.13.2 --locked
FUZZ_SECONDS=1800 ./fuzz.sh
```

An input that broke a promise lands in `work/artifacts/TARGET/`; replay it on stable with
`FUZZ_INPUTS=work/artifacts cargo test --release -p platodb-conformance --test fuzzed -- --nocapture`, and once
fixed, copy it into `../platodb/fuzz/regress/TARGET/`.

sqllogictest at scale: `./slt.sh` (or `PARTS="index" ./slt.sh` for one part).

## Results

`results/raw/ch24-*`: `ch24-run-mac.txt` (run.sh with PostgreSQL), `ch24-build-mac.txt` (fmt, clippy, the tests),
`ch24-found-mac.txt` (each bug shown by a run without its fix), `ch24-proptest-shrink-mac.txt` (proptest shrinking
the -0.0 case), `ch24-elle-mac.txt` (the history's tally and elle-cli's verdict), `ch24-earlier-mac.txt` (the
earlier chapters' `run.sh` on this build), `ch24-fuzz-db24.txt` (the fuzzing campaign on the lab VM),
`ch24-slt-db24.txt` (all of sqllogictest on the lab VM).

Tests that read other chapters' folders: none new. `run.sh` reads only `code/platodb/`; `examples/seeds.rs` reads
`conformance/` there.
