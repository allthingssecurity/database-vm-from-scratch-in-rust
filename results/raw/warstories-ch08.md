# War stories, chapter 8

## 1. Chapter 6's war story 5, settled: journal commits from a growing WAL (db3)

What happened: chapter 6 measured 2,202 commits/s for 2,000 one-row commits on db1 and faster commits with 10,000,
and suspected the WAL's growth. Evidence (ch08-trace-ch07-db3.txt, chapter 7's binary): platodb 958 ext4 journal
commits for 2,000 commits, fdatasync median 387 us in the first half and 143 us in the second; SQLite 3.54.1 (WAL,
synchronous=FULL) 871 journal commits, 413 us then 135 us. Both call fdatasync (not fsync). Cause, proved: every
commit before the first checkpoint (1,000 frames) grows the WAL, so fdatasync must commit ext4's journal for the
new size and blocks; after the checkpoint the WAL is overwritten and the journal is left alone.
Fix: the WAL grows by 256 frames (about 1 MiB) of zeros written for real (PostgreSQL's wal_init_zero idea).
ch08-trace-db3.txt: 8 journal commits, fdatasync 133 us in both halves; bench 7,368 commits/s (SQLite 3,184).

## 2. "Stop at the first failed sync" was not enough: reopen, build on lost frames, lose reported commits

What happened: platodb already stopped a connection after a failed sync (chapter 6's `broken`). The new random test
(tests/sync.rs) fails one sync the Linux way (writes dropped from the disk, still readable from the cache), reopens
the database on the same files, commits more, then crashes. In a throwaway build without the renewal at the first
write, 74 of 300 rounds lost a commit reported after the reopening (ch08-norenew-mac.txt; first failure in round 3).
Cause: recovery reads the failed transaction's frames from the cache; later commits append after them and sync;
the disk never got the failed frames, the CRC chain breaks there and recovery stops before every later commit.
Fix: the first write transaction after open checkpoints all committed frames (rewriting and syncing the pages) and
restarts the WAL with a synced header (PostgreSQL's end-of-recovery checkpoint). 300 rounds, 3,196 later commits,
none lost. Limit (spec 13.1.3): another connection already open elsewhere is not told.

## 3. A broken connection could still checkpoint

What happened: the first sync test asserted that every call on a connection after a failed sync returns Broken;
`Pager::checkpoint()` did not: it called write_txn directly and skipped `usable()`. A broken connection could have
copied frames whose sync had failed into the database file. Fixed: checkpoint checks usable() first.

## 4. With syncs off, even the file system's setup vanished (dm-flakey, db3)

What happened: the first `PLATODB_SYNC=off ./flakey.sh` trial stopped at once with "Permission denied" on p.db
after the first cut: the `chown` of the freshly made file system had never been committed to ext4's journal, so
drop_writes threw it away along with the commits. The script now syncs after mkfs, chown and init. The real
results: 20 of 20 cuts lost every commit (ch08-flakey-off-db3.txt); with syncs on, 50 of 50 kept every reported
commit (ch08-flakey-full-db3.txt). Also: `dmsetup suspend` without --nolockfs freezes ext4 and writes out the page
cache first, which would hide exactly the losses the test looks for (xfstests uses --nolockfs).

## 5. dm-log-writes replay with syncs off: the database file never existed

What happened: replaying the sync-off recording (ch08-powerloss-off-db3.txt), 302 of 315 points after `init` had no
p.db at all, and 2 had fewer commits than reported; 300 commits made only 540 log entries, 11 flushes, 10 FUA
writes, all ext4's own. With syncs on: 1,937 entries, 356 flushes, 49 FUA, 855 points, 0 failures
(ch08-powerloss-full-db3.txt).

## 6. On Linux `fsync` mode is slower than `full`, not just safer-sounding

ch08-bench-db3.txt: platodb `fsync` 2,607 commits/s against `full` (fdatasync) 7,368. ch08-fsync-cost-db3.txt shows
why: fsync commits ext4's journal whenever the file's change time moved (1,249 journal commits in 10,000 fsyncs,
FUA metadata writes), fdatasync never on pre-written blocks.

## 7. Tooling: replay-log --number-entries

xfstests d07dca72 lists `--number-entries` in replay-log's usage but its option parser rejects it (prints usage).
powerloss.sh counts the entries from `-v` output instead (research/notes-ch08.md).
