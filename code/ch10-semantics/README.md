# Chapter 10: One semantics, two builds

The chapter writes down what each instruction means (NULL and three-valued logic, comparison and collation,
integer and float arithmetic, casts, text, errors, determinism: spec chapters 11 and 13.2) and adds 13 instructions:
`cast`, `and`, `or`, `not`, `is_distinct`, `mul`, `div`, `rem`, `neg`, `length`, `lower_ascii`, `now`, `random`.
The new crate `platodb-conformance` runs the conformance suite (`code/platodb/conformance/`: key and row vectors,
and 13 files of VM programs with their expected output, 102 cases) and writes a transcript of everything the cases
produced, so that two builds can be compared byte for byte.

Files here: `run.sh`/`run.ps1` (the chapter's story), `build.sh`/`build.ps1` (all tests), `mint.pasm` (a new
session's id and expiry from the host's clock and random numbers), `sqlite.sql` and `pg.sql` (the same rules asked
of SQLite and PostgreSQL), `collation.sh` (one pair of strings sorted by glibc 2.27 and 2.39, in Docker),
`mindiv.c` (-2^63 / -1 done by the CPU's own divide instruction: arm64 returns -2^63, x86-64 raises SIGFPE).

**Machine:** your own, any OS. No timings: every number printed is a count, a checksum or a value.

## Run it

```
$ ./build.sh                          # all tests (Windows: .\build.ps1)
$ ./run.sh                            # the suite on every build you have (Windows: .\run.ps1)
$ SQLITE3=/path/to/sqlite3 ./run.sh   # plus sqlite.sql (SQLite 3.54.1 built as in chapter 3)
$ psql -X -f pg.sql                   # on a machine with PostgreSQL 19 (results/raw/ch10-pg-db10pg.txt)
$ ./collation.sh                      # on Linux with Docker (results/raw/ch10-collation-db10pg.txt)
$ cc -O0 mindiv.c -o mindiv && ./mindiv   # results/raw/ch10-mindiv-mac.txt for both CPUs
```

`run.sh` runs the suite with the native build; with wasmtime installed (chapter 2), with the `wasm32-wasip2` build
too; and on an Apple silicon Mac with Rosetta 2, with an x86-64 build as well, after

```
$ rustup target add x86_64-apple-darwin
```

It then compares each build's transcript with the native one (`cmp`), shows that the reports differ only in their
build line, and counts the results of six functions of the platform's maths library that differ between builds.

By hand, from `code/platodb` after `cargo build --release`:

```
$ target/release/platodb-conformance                  # the suite in ./conformance
$ target/release/platodb-conformance --transcript t.txt
$ target/release/platodb-conformance --about          # target, the CPU's NaN, libm checksums
$ target/release/platodb init h.db && target/release/platodb run h.db ../ch10-semantics/mint.pasm
$ PLATODB_NOW=ts:1796169600000000 PLATODB_SEED=10 target/release/platodb run h.db ../ch10-semantics/mint.pasm
$ wasmtime run --dir conformance::conformance target/wasm32-wasip2/release/platodb-conformance.wasm
```

PowerShell: `$env:PLATODB_NOW = 'ts:1796169600000000'; $env:PLATODB_SEED = '10'` before the run,
`Remove-Item Env:PLATODB_NOW, Env:PLATODB_SEED` after.

## What you should see

13 files, 102 cases, all pass, transcript of 246 lines with CRC32C `09918ab9`, on every build. `--about` prints
`7ff8000000000000` for inf - inf on arm64 and in wasm32 under wasmtime on arm64, `fff8000000000000` on x86-64, and
`7ff8000000000000` for all of them once canonical. The libm counts differ by platform. `mint.pasm` prints a new id
and time on each run, and the same row on every build with the fixed host.

## Results

`results/raw/ch10-*-mac.txt` (the author's Mac), `results/raw/ch10-*-db10pg.txt` (PostgreSQL 19 and glibc on a GCP
e2-small, Ubuntu 24.04, deleted afterwards).
