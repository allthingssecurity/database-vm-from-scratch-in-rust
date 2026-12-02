# War stories, chapter 2

## 1. The same fdatasync, three times slower (db1, 2026-12-02)

What happened: the first quick fdatasync check on a fresh db1 (fio, 8 KiB sequential writes, fdatasync after
each, on /mnt/ssd) gave 2,997 writes/s with fdatasync at 322 us average. The probe had measured 9,719/s and 96 us
on the same kind of VM and disk (probe-fio-db.txt).

First guess, wrong: ext4's lazy inode-table initialisation after mkfs. ch02-lazyinit-db1.txt shows it is real
(133 MiB/s of background writes for about 50 s after inside-ssd-mount.sh, then the ext4lazyinit thread is gone),
but the fdatasync cost stayed at 286 us after it finished.

Cause, proved (ch02-vm-check-db1.txt): fio lays out a new file for a write job with fallocate, so its blocks are
allocated but flagged unwritten. Every write into an unwritten extent changes metadata (the extent becomes
written), and fdatasync must commit the ext4 journal for that: 10,239 jbd2 commits for 10,240 writes, 3,381
writes/s, fdatasync 285 us average. Over the same file again (all blocks written, filefrag shows 0 unwritten): 0
journal commits, 10.2k writes/s, 86 us. The probe laid its 8 GiB file out with real writes first, which is why
it saw the fast number.

Why it matters: it may be part of the probe's open puzzle (SQLite WAL synchronous=FULL at 2,070 commits/s
against 9,700/s for a plain fdatasync loop): a WAL that grows, or is preallocated without being written, pays a
journal commit per sync until it wraps after a checkpoint (so it cannot be the whole story for 10,000 commits;
trace it). PostgreSQL's wal_init_zero (default on) fills new WAL segments with zeros for this
reason. Chapters 5 and 7 should preallocate and write the WAL, and trace SQLite with strace -T to confirm.

## 2. Exit status 2 becomes 1 under wasmtime (Mac, 2026-12-02)

`platodb --frobnicate` exits with 2 natively and with 1 as wasm32-wasip2 under wasmtime 51 (ch02-wasm-mac.txt;
the native exit status is in ch02-run-mac.txt and ch02-run-db1.txt). WASI 0.2's `exit` takes a `result` (success or failure only); `exit-with-code` is unstable in
0.2. `-S cli-exit-with-code=y` does not change it, because Rust's std for wasip2 calls `exit`. Consequence for
chapter 9: the conformance suite compares output bytes and the SQLSTATE platodb prints, never process exit codes
beyond zero/non-zero.
