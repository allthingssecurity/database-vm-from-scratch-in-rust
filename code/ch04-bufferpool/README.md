# Chapter 4: The buffer pool and memory

The chapter adds the `platodb-store` crate: the `Vfs` trait with a native backend (`store::os`: `pread`/`pwrite`
on Unix, `seek_read`/`seek_write` loops on Windows), an in-memory one and a fault-injecting one; the buffer pool
(frames, pin guards, dirty pages, write-back) with three replacement policies (LRU, CLOCK, 2Q); and the pager, the
only code that reads and writes the database file. `platodb init` and `inspect` now go through the pager, and
`platodb debug` gains `grow`, `pages`, `cache` and `memory`.

**Machine:** your own (Linux or macOS; Windows comes later). No lab VM. Every number `run.sh` prints is a count from a seeded
workload, so it is the same on every machine.

## Run it

Linux and macOS:

```
$ ./build.sh
$ ./run.sh
```

Windows (PowerShell):

```
> .\build.ps1
> .\run.ps1
```

`run.sh` writes its files to `work/` in this folder (`big.db` is 40 MB) and takes under a minute. It skips the
wasm part if `wasmtime` is not on the PATH.

## What you should see

`build.sh` passes 53 tests; two of them are examples that must not compile. `run.sh` shows the pager's trace (dirty
pages written when they are evicted), a page with one flipped bit rejected as `page 2: checksum mismatch`, and hit
rates for 1,000,000 Zipf-distributed lookups over 10,000 pages: with 500 frames LRU 58.54%, CLOCK 57.39%, 2Q
64.81%. With 2,000 frames and a full scan every 2,000 lookups, LRU and CLOCK fall from about 76% to 62.52%; with
the scans reading pages once, all three are back. Under wasmtime, a pool of 512 frames grows linear memory from 17
to 50 pages of 64 KiB, and dropping the pool does not shrink it.

## Results

`results/raw/ch04-*-mac.txt` (the author's Mac).

## The commands one by one

The chapter shows four of these; `run.sh` runs all of them in this order. Build first (`./build.sh`), then work in
`work/` with `P=../../platodb/target/release/platodb` (PowerShell: `$P = "..\..\platodb\target\release\platodb.exe"`,
`$env:PLATODB_TRACE = 'pager'` instead of the inline variable, and `& $P` for `$P`).

The pager at work (section 4.4):

```
$P init small.db
PLATODB_TRACE=pager $P debug grow small.db 6 frames=2         # dirty pages written when evicted
PLATODB_TRACE=pager $P debug cache small.db frames=2 lookups=5 policy=lru   # reads, clean evictions, 1 hit in 5
$P debug flip small.db 8292                                   # flip one bit: byte 100 of page 2
$P debug pages small.db || echo "exit status $?"              # page 2 refused: checksum mismatch
```

Three policies on a skewed workload (sections 4.7 and 4.8):

```
$P init big.db && $P debug grow big.db 10000                  # 10,000 pages, 40 MB
$P debug cache big.db                                         # 500 frames, 1,000,000 lookups
$P debug cache big.db frames=100 lookups=200000               # 1% of the file
$P debug cache big.db frames=2000 lookups=200000              # 20% of the file
$P debug cache big.db frames=2000 lookups=200000 scans=100    # a full scan every 2,000 lookups
$P debug cache big.db frames=2000 lookups=200000 scans=100 once=yes   # the scans read each page once
```

Memory (section 4.9; the wasm build needs `wasmtime`):

```
$P debug memory 512                                           # the default pool, natively
cd ../../platodb && cargo build --release -p platodb-cli --target wasm32-wasip2
wasmtime run target/wasm32-wasip2/release/platodb.wasm debug memory 512     # linear memory 17 -> 50 pages
wasmtime run target/wasm32-wasip2/release/platodb.wasm debug memory 16384   # 64 MiB pool: 1,054 pages, kept
```

The borrow-checker examples of section 4.3 are compile-fail doctests on `PageRef` in
`platodb-store/src/pool.rs`; `cargo test -p platodb-store --doc` runs them.
