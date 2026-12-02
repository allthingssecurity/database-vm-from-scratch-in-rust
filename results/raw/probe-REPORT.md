# Lab probe: "A Relational Database from Scratch in Rust"

Date 2026-12-02, zone us-central1-a, Ubuntu 24.04 (stock kernel 7.0.0-1018-gcp unless
a file's header says otherwise). Two VMs, both deleted at the end (05:29 UTC):

- `fsprobe1`: n2-standard-2 (2 vCPU, 8 GB), 1 x 375 GB local NVMe SSD, 50 GB pd-balanced boot disk.
  Created before the topic change, so it keeps its old name.
- `dbprobe-n1`: n1-standard-1 (1 vCPU, 3.75 GB), 1 x 375 GB local NVMe SSD, 20 GB pd-standard boot disk.
  Used to check the cheapest machine with a local SSD, and for the browser/WASM probes.

Every number below is in a `probe-*.txt` file next to this one.

## Prices (us-central1, on demand, from the Cloud Billing catalog today)

| Item | Price | Per hour |
|---|---|---|
| n1-standard-1 (1 vCPU, 3.75 GB) | $0.031611/vCPU-h + $0.004237/GB-h | $0.0475 |
| n2d-standard-2 (2 vCPU, 8 GB) | $0.027502/vCPU-h + $0.003686/GB-h | $0.0845 |
| n2-standard-2 (2 vCPU, 8 GB) | $0.031611/vCPU-h + $0.004237/GB-h | $0.0971 |
| n2-standard-4 (4 vCPU, 16 GB) | same rates | $0.1942 |
| Local SSD, 375 GB (one device, the minimum) | $0.080/GB-month | $0.0411 |
| pd-balanced 30 GB / pd-standard 30 GB | $0.100 / $0.040 per GB-month | $0.0041 / $0.0016 |

So: **n1-standard-1 + SSD = about $0.09/h**, **n2-standard-2 + SSD = about $0.14/h**,
n2-standard-4 + SSD = about $0.24/h (30 GB pd-balanced boot disk included). Sustained-use
discounts not counted. Stopping a VM with a local SSD throws the SSD's data away (tested, see below),
so these VMs get deleted, not parked.

**Cost of this probe:** fsprobe1 about 47 min x $0.145/h = $0.11; dbprobe-n1 about 34 min x $0.09/h
= $0.05. **Total about $0.17.**

## Recommendation

| VM | Machine | $/h | Use |
|---|---|---|---|
| db1 | n2-standard-2 + 1 local NVMe SSD | 0.14 | storage engine: pager, WAL, fsync, crash tests, fio |
| db2 | n2-standard-2 + 1 local NVMe SSD | 0.14 | B-tree, SQL front end, executor; PostgreSQL/SQLite comparisons |
| db3 | n2-standard-2 + 1 local NVMe SSD | 0.14 | browser/WASM part (Playwright, OPFS), verification runs |
| db4 | n2-standard-4 + 1 local NVMe SSD | 0.24 | concurrency/MVCC and scaling: pgbench -c 8 is CPU-bound on 2 vCPUs |

Create them with the new `code/lab/ssd-vm.sh dbN [MACHINE]`.

Reader lab VM:
- Parts without storage measurements (parser, planner, executor, in-memory structures):
  the free e2-micro (`free-vm.sh`), as in earlier books. Not probed this time.
- Parts that measure durability or I/O: **n1-standard-1 + local SSD, about $0.09/h**
  (`ssd-vm.sh db-lab n1-standard-1`). Its SSD measured the same as the n2's (table below); it
  builds a 100-crate Rust binary in 5.5 min and runs Playwright with all three browsers.
- Do not let readers measure fsync on the boot disk: PD numbers depend on the disk's size and type
  (we measured a 50 GB pd-balanced; a 30 GB pd-standard will be slower, not measured).

## What works, what doesn't

| Check | Result |
|---|---|
| n2-standard-2 `--local-ssd=interface=NVME` | works (no need for c3/c3d); n1-standard-1 works too |
| Which disk is which | boot PD is virtio-SCSI `sda`; local SSD is `nvme0n1`, Google NVMe `1ae0:001f` at 00:04.0, driver `nvme`, `/dev/disk/by-id/google-local-nvme-ssd-0` |
| Volatile write cache | enabled on both: NVMe feature 6 WCE=1, `vwc 0x1`; `write_cache` = write back, `fua` = 1 on nvme0n1 and sda. fsync really sends a flush, and the local SSD's flush is cheap |
| SSD geometry | 4096-byte logical and physical blocks, MDTS 9 (2 MiB), 2 I/O queues on 2 vCPUs (16 offered), 1 namespace |
| dm-log-writes, dm-flakey, dm-delay, dm-snapshot | all load on the stock 7.0.0-1018-gcp kernel (`dmsetup targets` lists them); dm-dust is missing |
| kill -9 of PostgreSQL during pgbench | restart replays WAL ("redo done ... elapsed 1.94 s"), data intact |
| `gcloud compute instances reset` during pgbench | local SSD data survives a reset; ext4 "recovery complete"; PostgreSQL redo 0.62 s; history rows 21,074 before, 36,194 after |
| Stop/start (resize.sh) | local SSD is discarded: comes back blank, `nofail` in fstab lets the VM boot, `inside-ssd-mount.sh` makes a fresh file system |
| PostgreSQL 18 from PGDG | 18.7, installs in 32 s with the PGDG script; second cluster on the SSD with `pg_createcluster 18 nvme -d /mnt/nvme/pg/18 -p 5433` |
| SQLite CLI | Ubuntu 24.04 has only 3.45.1 (2024-01-30); sqlite-wasm on npm is 3.54.1 |
| psql / psycopg | psql 18.7; `python3-psycopg` 3.1.17 from Ubuntu |
| Rust | Ubuntu `rustc-1.97` (1.97.1); rustup stable is 1.100.1; `wasm32-unknown-unknown` installs with rustup |
| wasm-bindgen-cli | 0.2.130, `cargo install --locked`: 214 s on n2-standard-2, 332 s on n1-standard-1, 650 MB peak RSS. A trivial wasm-bindgen module builds (19.5 KB .wasm) and runs from Node. wasm-pack 0.15.1 is on crates.io (not installed) |
| Node / Playwright | Node v26.14.0 (current LTS, nodejs.org tarball); Playwright 1.65.2; `npx playwright install --with-deps chromium firefox webkit` took 80 s |
| OPFS `createSyncAccessHandle` in a Worker, headless | **works in Chromium 159, Firefox 159 and WebKit 27.2** |
| sqlite-wasm `opfs-sahpool` VFS, headless | works in all three (journal mode reported as `delete`) |

## Baseline numbers

fio on ext4, 8 GiB file, 20 s per pattern (`probe-fio-db.txt`, fsprobe1, stock kernel):

| Pattern | Local NVMe SSD | Boot PD (50 GB pd-balanced) |
|---|---|---|
| 4k randread QD1, io_uring, O_DIRECT | 7,108 IOPS, p50 121 us | 2,471 IOPS, p50 367 us |
| 4k randread QD1, psync, O_DIRECT | 7,241 IOPS, p50 129 us | 2,406 IOPS, p50 395 us |
| 4k randread QD1, psync, buffered (cold cache) | 7,114 IOPS, p50 131 us | 2,375 IOPS, p50 403 us |
| 4k randread QD32, io_uring | 177,828 IOPS, p99 309 us | 3,579 IOPS, p50 9.6 ms |
| 4k randwrite QD1, io_uring | 14,419 IOPS, p50 60 us | 2,705 IOPS, p50 317 us |
| 4k randwrite QD32, io_uring | 100,004 IOPS | 3,588 IOPS |
| 128k seq read QD32 | 737 MB/s | 163 MB/s |
| 128k seq write QD32 | 410 MB/s | 163 MB/s |
| 8k randwrite + fdatasync each, buffered | 9,567/s, fdatasync p50 94 us, p99 144 us | 2,279/s, p50 408 us, p99 586 us |
| 8k seq write + fdatasync each, buffered (WAL-like) | 9,719/s, p50 95 us | 2,272/s, p50 408 us |
| 8k seq write O_DIRECT + fdatasync | 10,167/s (write 71 us + fdatasync 23 us) | 2,376/s (354 us + 54 us) |
| 8k seq write O_DSYNC | 10,090/s, p50 96 us | 2,357/s, p50 416 us |

n1-standard-1's SSD (`probe-fio-db-n1.txt`, 10 s runs) is the same device: 6,738 IOPS QD1 randread,
174,816 QD32, 97,068 randwrite QD32, 737/410 MB/s, 8,766 fdatasync/s.

Raw device, generic 7.0.0-44 kernel, first 16 GiB preconditioned (`probe-fio-raw.txt`): 180,009
randread IOPS (QD32 x 2 jobs), 100,014 randwrite IOPS, 737 MB/s read, 410 MB/s write. These are the
SSD's ceilings; the file-system numbers above reach them.

pgbench, scale 10, 60 s, synchronous_commit=on, wal_sync_method fdatasync, shared_buffers 128 MB
(`probe-pgbench.txt`):

| | Local NVMe SSD | Boot PD |
|---|---|---|
| -c 1 | 1,244 tps, 0.80 ms | 863 tps, 1.16 ms |
| -c 8 -j 2 | 2,754 tps, 2.91 ms | 2,791 tps, 2.87 ms |
| -c 1, synchronous_commit=off (30 s) | 1,677 tps, 0.60 ms | 1,675 tps, 0.60 ms |

SQLite 3.45.1 CLI, WAL mode, 10,000 single-row autocommit inserts (`probe-sqlite.txt`):

| | Local NVMe SSD | Boot PD |
|---|---|---|
| synchronous=FULL | 4.83 s, 2,070 commits/s | 5.04 s, 1,983 commits/s |
| synchronous=NORMAL | 0.17 s, 59,596 commits/s | 0.18 s, 54,333 commits/s |
| 1,000,000 rows in one transaction | 0.47 s | 0.54 s |

Browser, headless, persistent profiles on the local SSD, n1-standard-1 (`probe-browser-opfs.txt`):

| | Chromium 159 | Firefox 159 | WebKit 27.2 |
|---|---|---|---|
| OPFS: 10,000 x 4 KiB `write()`, `flush()` every 100 | 338 ms (flushes 69 ms) | 1,466 ms (flushes 80 ms) | 143 ms (flushes 112 ms) |
| OPFS: 10,000 x 4 KiB `read()` | 22 ms | 528 ms | 29 ms |
| sqlite-wasm 3.54.1, 10,000 inserts, 1 transaction | 266 ms | 111 ms | 219 ms |
| sqlite-wasm, 10,000 inserts in 1,000 transactions | 3,011 ms | 5,811 ms | 2,999 ms |

## Conclusions for the book

1. **Commit latency is the story.** A WAL-style 8k write + fdatasync costs about 96 us on the local
   SSD and 410 us on the PD, so a single-client commit loop tops out near 10,000/s vs 2,300/s.
   pgbench -c 1 shows it (1,244 vs 863 tps), and synchronous_commit=off removes the gap (both 1,676 tps).
2. **QD1 hides the device.** At queue depth 1 io_uring, psync and buffered reads are within 3% of each
   other (about 7,100 IOPS); queue depth 32 gives 25 times more (178k). Good material for a chapter
   on why a database wants many I/Os in flight.
3. **O_DIRECT changes where the time goes**: the write itself waits (71 us) and the fdatasync is
   nearly free (23 us); buffered, the write is 5 us and fdatasync 95 us. Total is about the same.
4. **pgbench -c 8 is CPU-bound on 2 vCPUs** (same tps on PD and SSD), hence db4 with 4 vCPUs for the
   concurrency chapters.
5. **SQLite FULL commits are far below the fdatasync rate on the SSD** (2,070/s vs 9,700/s), and
   barely better than on the PD. Each commit appends to a growing WAL file, so ext4 probably has to
   commit a journal transaction per fsync. Not traced yet: a good open question for the WAL chapter
   (strace -T + preallocated file).
6. **Crash testing is ready on the stock kernel**: dm-log-writes and dm-flakey load, kill -9 and VM
   reset both work, and the local SSD keeps its data across a reset (not across a stop).
7. **Browser target is viable on Linux headless**: all three engines give a sync OPFS handle in a
   Worker and run sqlite-wasm on opfs-sahpool. A commit costs about 3 ms in Chromium/WebKit and
   about 6 ms in Firefox (Firefox's timer is coarse: whole milliseconds). Use persistent contexts
   (`launchPersistentContext`) so OPFS lives on disk, not in an incognito profile.
8. Storage observation, from a 2-second fio check before preconditioning (not kept in a file): QD1
   reads of never-written SSD blocks took 41 us p50, written blocks 121-144 us. Always precondition
   before measuring reads.

## Lab scripts (code/lab)

Adapted from the JVM book: `env.sh` and `free-vm.sh` comments use db names; removed
`inside-hsdis-setup.sh`, `push-tag.sh`, and the Rust-kernel scripts. New or changed:

- `ssd-vm.sh NAME [MACHINE]`: VM with one local NVMe SSD (default n2-standard-2), mounts it.
- `inside-ssd-mount.sh`: ext4 labelled `ssd` on the local SSD, mounted at `/mnt/ssd` with `nofail`.
  Tested on dbprobe-n1 (twice, then again after a stop wiped the SSD).
- `inside-vm-setup.sh` / `setup-vm.sh`: swap, Ubuntu rustc-1.97, PostgreSQL 18 (PGDG), sqlite3,
  libsqlite3-dev, python3-psycopg, fio, nvme-cli, perf, strace, gdb. Tested on dbprobe-n1
  (`probe-lab-scripts.txt`).
- `resize.sh`: on a VM with a local SSD, stops with `--discard-local-ssd=true` (KEEP_SSD=1 asks to
  preserve it). Tested: n1-standard-1 to n1-standard-2.
- `ssd-vm.sh` itself was not run end to end; it uses the same `gcloud` flags that created dbprobe-n1.

The probe scripts themselves are in `code/probe/`: fio-db.sh + fioparse.py, pg-install.sh,
pgbench.sh, sqlite-bench.sh, crash-*.sh, wasm-probe.sh, web-install.sh, the OPFS and sqlite-wasm
pages with run.mjs (`web/`), and the trivial wasm-bindgen crate (`wasmhello/`). They are probe code,
not chapter code yet.
