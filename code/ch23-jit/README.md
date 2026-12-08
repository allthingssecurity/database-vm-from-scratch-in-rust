# Chapter 23: A JIT to WebAssembly

The chapter makes platodb's slowest question of chapter 19, Q1 derived from TPC-H, do less work, and then makes
the work left cost less. First the work: GROUP BY gets a **group table** (hash aggregation) and ORDER BY with a
constant LIMIT a **top-N sorter**, so Q1 no longer sorts 591,504 pairs into 16 runs on disk to find 4 groups.
Then the cost: a **JIT** writes each verified program as a WebAssembly module, which wasmtime (Cranelift) turns
into machine code natively and the browser's own engine in a browser. Compiled code runs the instructions that
need only registers (jumps, arithmetic, comparisons, logic) and hands every other one back to the interpreter, so
the results, the errors, the fuel and the instruction counts stay the interpreter's.

What changed in platodb:

- **Group tables** (`platodb-vm/src/group.rs`; spec 2.3.5, 8.2.11): cursor mode 6, `.group cN rA rB ...`, and the
  instruction `group c, k, L` (0x3c). The registers named in the declaration hold the current group's values;
  `group` saves them, finds the row's group by its key in a hash table and loads it, or makes it. `first` and `next`
  walk the groups in key order. No spilling. 55000 for a `group` after `first`, 42809 for the wrong instruction.
- **Top-N sorters** (`platodb-vm/src/sort.rs`; spec 2.3.1): `.sorter cN top N`, a heap of the first N pairs in key
  then arrival order (N up to 10,000). The pairs it drops are counted.
- **The planner** (`platodb-sql/src/query.rs`, `plan.rs`; spec 13.4.2): GROUP BY in a group table when the groups
  it expects (the product of the grouping columns' distinct values from `ANALYZE`) fit in query memory, else in a
  sorter as before; ORDER BY with constant LIMIT (and OFFSET) in a top-N sorter. `EXPLAIN QUERY PLAN` says which.
  `PLATODB_DISABLE=hashagg,topn` (and `Database::set_sort_methods`) gives back chapter 19's plans.
- **The JIT** (`platodb-vm/src/jit.rs`, the new crate `platodb-jit`; spec 13.6): what compiles, the blocks, the
  slots compiled code keeps the registers in, the switch from the interpreter at a block's start (tiering), and the
  exits back to it. `platodb-jit/src/codegen.rs` writes the WebAssembly with `wasm-encoder`; `lib.rs` runs it in
  wasmtime 51 (feature `native`, on by default, never on a wasm target). The command line and the conformance program
  have a cargo feature `jit`, off by default: `cargo build -p platodb-cli --features jit`.
  `PLATODB_JIT=off|on|always|N` (on: compile a program once its runs have executed 60,000 instructions),
  `PLATODB_TRACE=jit` prints a line per program compiled.
- **The browser** (`platodb-web`, feature `jit`): four more imports (`jit_compile`, `jit_instance`, `jit_enter`,
  `jit_free`) and the export `pdb_jit`; `web/suite-worker.js` here provides the imports with `new
  WebAssembly.Module` and `new WebAssembly.Instance`, giving each instance platodb's own memory.
- **Tests**: `platodb-jit/tests/suite.rs` (every program of `conformance/vm` interpreted and compiled, its module
  validated by wasmparser), `platodb-jit/tests/diff.rs` (500 random programs both ways), `platodb-conformance/tests/
  suite.rs` (every SQL case with group tables and top-N sorters and without), `conformance/vm/group.pasm` and
  `conformance/sql/groups.sql` (new cases).

Files here: `run.sh`/`run.ps1` (the chapter's story, counts only), `build.sh`/`build.ps1` (all tests),
`timing.sh` (the timings, Linux lab VM only), `sum.pasm` (a loop of four instructions a pass, a million passes),
`web/` (the suite page and worker with the JIT), `test/suite.mjs` (the suite in Playwright's browsers).

**Machine:** your own, any OS, with Rust 1.100.1 (`code/platodb/rust-toolchain.toml`). No timings: every number
`run.sh` prints is a count. For the browser part, Node.js 22 or later and chapter 20's `install.sh` (Playwright and
its browsers).

## Run it

```
$ ./build.sh                            # all tests (Windows: .\build.ps1)
$ BROWSERS="chromium webkit" ./run.sh   # the story (Windows: .\run.ps1, no browsers)
```

`BROWSERS` picks the browsers for the suite with the JIT (unset: no browser part); `WORK=DIR` the folder for the
files (`work/` here by default). With wasmtime on the PATH, `run.sh` also runs the suite on the wasm32-wasip2 build,
interpreted only: a WASI program cannot make machine code, so there the JIT stays off.

## More commands

The WebAssembly the JIT writes for a program, in the text format, after a line of counts:

```
cd ../platodb
cargo run -q --release -p platodb-jit --example wat ../ch23-jit/sum.pasm
```

The random programs with another seed and count, and what compiling costs in counts:

```
cargo run -q --release -p platodb-jit --example diff 100000 7
cargo run -q --release -p platodb-jit --example cost ../ch23-jit/sum.pasm
```

A question compiled before its first instruction, with the trace line, on run.sh's lineitem file:

```
PLATODB_JIT=always PLATODB_TRACE=jit PLATODB_PAGES=1 \
  target/release/platodb sql ../ch23-jit/work/lineitem.db "$(sed -n 6p ../ch19-columns/tpch.sql)"
```

Chapter 19's plans for comparison: `PLATODB_DISABLE=hashagg,topn`.

## Timings (Linux lab VM)

`timing.sh` times Q1 and Q6 (rows and column copy) four ways with hyperfine (chapter 19's plan interpreted, this
chapter's plan interpreted, compiled before the first instruction, and the default), `sum.pasm` both ways, and runs
`cost --time` (compile and instance times, nanoseconds an instruction both ways, the break-even point). Run
`run.sh` first with `WORK` on the Local SSD, then `WORK=... ./timing.sh`.

## Tests that read other chapters' folders

- `run.sh`, `run.ps1` and `timing.sh` read `../ch19-columns/tpch.sql` and `../ch19-columns/analytics.sql` (the
  questions of chapter 19).
- `test/suite.mjs` imports `../../ch20-browser/test/browsers.mjs`, and with it chapter 20's Playwright
  (`../ch20-browser/node_modules`); `run.sh` installs chapter 20's locked packages there if they are missing.
