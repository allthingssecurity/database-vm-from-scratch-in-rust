# Chapter 4: The buffer pool and memory

The chapter adds the `platodb-store` crate: the `Vfs` trait with a native backend (`store::os`: `pread`/`pwrite`
on Unix, `seek_read`/`seek_write` loops on Windows), an in-memory one and a fault-injecting one; the buffer pool
(frames, pin guards, dirty pages, write-back) with three replacement policies (LRU, CLOCK, 2Q); and the pager, the
only code that reads and writes the database file. `platodb init` and `inspect` now go through the pager, and
`platodb debug` gains `grow`, `pages`, `cache` and `memory`.

**Machine:** your own (Linux, macOS or Windows). No lab VM. Every number `run.sh` prints is a count from a seeded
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
