# Chapter 7: Transactions, snapshots and locks

The chapter adds transactions to platodb's store: read transactions that see a snapshot (the WAL up to a mark),
one write transaction at a time under the writer lock, `begin`/`commit`/`rollback` on a `Connection`, checkpoints
that stop at the oldest reader's mark and restart the WAL only when no reader uses it, and byte-range locks on the
database file past any data (`store::os`: OFD locks on Linux and macOS, `LockFileEx` on Windows). The CLI gains
`platodb session FILE [busy=MS]` (one connection, one command per line) and `platodb debug hermitage DIR
[sqlite=PATH]` (the Hermitage isolation tests, each as two or three processes).

**Machine:** your own (Linux or macOS; Windows comes later). Every output is a transcript or a count, the same on every run;
the busy demo in `run.sh` depends on a 0.3 s head start. The book's outputs come from the author's Mac and the lab
VM db2 (n2-standard-2, Local SSD, `WORK=/mnt/ssd/ch07`).

## Run it

Linux and macOS:

```
$ ./build.sh
$ ./run.sh
$ SQLITE3=/path/to/sqlite3 ./run.sh      # the same tests on SQLite too
```

Windows (PowerShell):

```
> .\build.ps1
> .\run.ps1
```

`WORK=/some/dir` puts the files somewhere other than `work/`.

## The session in section 7.4

With `platodb` built (`code/platodb/target/debug/platodb`, or `cargo install --locked --path platodb-cli` in
`code/platodb`), in an empty folder:

```
$ platodb init t.db
$ printf 'put 1 10\nbegin\nget 1\nstate\nput 1 11\nstate\nrollback\nget 1\n' | platodb session t.db
```

In PowerShell, pipe the lines from one string with `` `n `` between them:
`"put 1 10`nbegin`nget 1`nstate`nput 1 11`nstate`nrollback`nget 1" | platodb session t.db`.
The output is in `results/raw/ch07-session-mac.txt`.

## What you should see

`build.sh` passes 81 tests, among them two connections on one file (snapshots, the writer lock, 40001 for a stale
snapshot, rollback, a checkpoint that stops at a reader), threads that transfer money and increment a counter
without losing an update, and the Hermitage tests as separate processes. `run.sh` prints every Hermitage
transcript and a summary (all ten anomalies prevented, on platodb and on SQLite 3.54.1), a process that gives up on
the writer lock at once and one that waits for it, and on Linux the locks of a reader and a writer in
`/proc/locks`.

## Results

`results/raw/ch07-*-mac.txt` (the author's Mac), `results/raw/ch07-*-db2.txt` (the lab VM).
