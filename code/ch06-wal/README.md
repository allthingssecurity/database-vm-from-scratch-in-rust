# Chapter 6: The write-ahead log and recovery

The chapter adds the write-ahead log to platodb: the WAL's bytes in `platodb-format` (module `wal`), and in
`platodb-store` the module `wal` (frames, chained CRC32C, commit, checkpoint, the scan that recovers), a pager that
reads through the WAL and writes changed pages only to it, and a fault-injecting Vfs that can crash and lose or
tear unsynced writes. The CLI gains `platodb check`, `platodb wal`, `platodb checkpoint` and `debug commits`,
`debug writer`, `debug crash` (the kill loop).

**Machine:** your own (Linux or macOS; Windows comes later). `run.sh` prints counts; the kill loop's counts depend on timing.
`bench.sh` prints commits per second, which depend on your machine and disk. The book's numbers come from the
author's Mac and from the lab VM db1 (n2-standard-2, Local SSD, `WORK=/mnt/ssd/ch06`).

## Run it

Linux and macOS:

```
$ ./build.sh
$ ./run.sh
$ SQLITE3=/path/to/sqlite3 ./bench.sh
```

Windows (PowerShell):

```
> .\build.ps1
> .\run.ps1
```

`WORK=/some/dir` puts the files somewhere other than `work/` (on the VM, on the local SSD). `run.sh` takes about a
minute; `bench.sh` runs 2,000 one-row commits five times on each side (`N=` changes the count).

## What you should see

`build.sh` passes 72 tests, among them the crash test on the fault-injecting Vfs (100 rounds of three crashes) and
the conformance vector `conformance/store/wal.txt`. `run.sh` shows one put going through the WAL, the WAL a killed
writer leaves, 500 kills with every reported commit present and the contents equal to a model after each, 6,000
simulated crashes with no committed transaction lost, a million sessions in one transaction that log 15,393
frames, and the wasm build writing the same file and recovering the native build's WAL.

## Commands the chapter mentions

`run.sh` runs all of these. To run one by itself, put `platodb` (from `code/platodb/target/release/`) on your
`PATH` and work in an empty directory:

```
$ platodb init t.db
$ PLATODB_TRACE=wal platodb kv put t.db 1 10 "'one'"   # one put through the WAL (6.3)
$ platodb init big.db
$ platodb debug load big.db 1000000                    # a million sessions, one transaction (6.4)
$ platodb init crashed.db
$ platodb debug crash crashed.db kills=500             # the kill loop (6.8)
$ platodb wal crashed.db                               # every frame of the WAL the last kill left (6.7)
$ platodb check crashed.db                             # recovery, then the checker (6.7)
```

The crash test on the fault-injecting Vfs with 2,000 rounds of three crashes (6.8), from `code/platodb`:

```
$ PLATODB_CRASHES=2000 cargo test -q --release -p platodb-store --test crash -- --nocapture
```

With wasmtime installed, `run.sh` also builds the wasm32-wasip2 binary and checks a copy of the killed writer's
files with it (6.7), in the work directory:

```
$ W=/path/to/code/platodb/target/wasm32-wasip2/release/platodb.wasm
$ cp crashed.db wasm-crashed.db && cp crashed.db-wal wasm-crashed.db-wal
$ wasmtime run --dir . "$W" check wasm-crashed.db
```

## Results

`results/raw/ch06-*-mac.txt` (the author's Mac), `results/raw/ch06-*-db1.txt` (the lab VM).
