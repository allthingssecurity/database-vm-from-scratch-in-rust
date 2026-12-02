# Chapter 8: Durable on every disk

The chapter makes a commit durable on Linux, macOS and Windows, and tests it with simulated power cuts.
platodb gains sync modes (`PLATODB_SYNC=full|barrier|fsync|off`; `full` is fdatasync on Linux, F_FULLFSYNC on
macOS, FlushFileBuffers on Windows), a sync of the directory after it creates a database and its WAL, a WAL that
grows by 1 MiB of zeros written ahead of its frames, and a rule for failed syncs: error 58030, no retry, the
connection stops, and the first write after reopening copies what recovery found into the database file again
and starts the WAL over. The CLI gains `debug writer ... step=yes` and `debug verify`.

**Machines:** `build.sh`/`run.sh` (and `.ps1`) on your own machine, any OS. `bench.sh` on any Unix (timings are
that machine's; the book's Mac numbers are the author's M4 Pro). The rest is Linux only, on the lab VM (n2-standard-2
with a Local SSD, `code/lab/ssd-vm.sh`), with root: `fsync-cost.sh`, `trace-commits.sh`, `get-replay-log.sh`,
`powerloss.sh`, `flakey.sh`.

## Run it

```
$ ./build.sh                                  # tests, every OS
$ ./run.sh                                    # sync tests, first write, 300 commits per mode
$ SQLITE3=/path/to/sqlite3 ./bench.sh         # commits per mode, 5 runs, and SQLite
```

On the lab VM (`WORK` on the Local SSD):

```
$ WORK=/mnt/ssd/ch08 ./fsync-cost.sh          # fdatasync, fsync, O_DSYNC, O_DIRECT: cost and requests
$ WORK=/mnt/ssd/ch08 ./trace-commits.sh       # ext4 journal commits under platodb and SQLite
$ ./get-replay-log.sh                         # xfstests replay-log
$ WORK=/mnt/ssd/ch08 ./powerloss.sh           # dm-log-writes: record, replay to every point, check
$ PLATODB_SYNC=off WORK=/mnt/ssd/ch08 ./powerloss.sh   # the same without syncs: must find losses
$ WORK=/mnt/ssd/ch08 ./flakey.sh              # dm-flakey drop_writes, 50 cuts
$ PLATODB_SYNC=off WORK=/mnt/ssd/ch08 ./flakey.sh
```

`trace-commits.sh` takes `P=` to trace another platodb binary (the book traced chapter 7's too).

Windows (PowerShell): `.\build.ps1`, `.\run.ps1`.

## What you should see

`build.sh` passes every test, among them `tests/sync.rs`: a failed sync is error 58030 and never retried, a
retried sync reports success for data that never reached the disk, a new file can vanish without a directory
sync, and 300 rounds of failed syncs, reopenings and crashes lose no reported commit. `powerloss.sh` replays the
log to every FLUSH, FUA write and commit mark and to 300 random points, and finds no failure with syncs on; with
`PLATODB_SYNC=off` it finds lost commits.

## Results

`results/raw/ch08-*-mac.txt` (the author's Mac), `results/raw/ch08-*-db3.txt` (the lab VM).
