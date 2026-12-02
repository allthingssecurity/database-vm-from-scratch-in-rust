# Chapter 6: The write-ahead log and recovery

The chapter adds the write-ahead log to platodb: the WAL's bytes in `platodb-format` (module `wal`), and in
`platodb-store` the module `wal` (frames, chained CRC32C, commit, checkpoint, the scan that recovers), a pager that
reads through the WAL and writes changed pages only to it, and a fault-injecting Vfs that can crash and lose or
tear unsynced writes. The CLI gains `platodb check`, `platodb wal`, `platodb checkpoint` and `debug commits`,
`debug writer`, `debug crash` (the kill loop).

**Machine:** your own (Linux, macOS or Windows). `run.sh` prints counts; the kill loop's counts depend on timing.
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

## Results

`results/raw/ch06-*-mac.txt` (the author's Mac), `results/raw/ch06-*-db1.txt` (the lab VM).
