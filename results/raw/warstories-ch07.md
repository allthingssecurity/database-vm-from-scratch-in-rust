# War stories, chapter 7

## 1. Chapter 6's "broken chain at frame 94", proven: a page stolen, changed again, written over its own frame

What happened: chapter 6's kill loop left a WAL whose scan stopped at frame 94 ("fails the crc chain") although
frames 90-93 were valid and frames 95-114 chained correctly from their stored predecessors (ch06-wal-mac.txt,
ch06-chain-mac.txt). Chapter 6 explained it as page 311 written again over its own uncommitted frame and the writer
killed before the commit recomputed the chain, but did not prove it (warstories-ch06.md, 3).
Proof (ch07-frame94-mac.txt): the files were still in code/ch06-wal/work. A copy, given to `debug writer` with
`from=3461` (transaction N is a function of the seed and N alone, and 3461 was in flight at the kill), committed
transaction 3461 from the same committed state. All 25 pages of frames 90-114 in the killed WAL are byte for byte
the final versions of the same pages in the replayed transaction, page 311 in frame 94 included. Frames 90-96 hold
the pages the killed writer's pool stole (the order differs from the replay's because its pool was warm), frames
97-114 the commit's flush in page order (44, 59, ... 597, skipping the stolen pages 22, 55, 77, 161, 311, 333, 527).
So page 311 was stolen into frame 94 in an earlier version, changed again, and the commit's flush wrote its final
version over frame 94 (between frames 105 and 106 in page order); the writer died after frame 114 and before
`rechain` rewrote frame 94's CRC. Frame 94's page is the final one, its CRC the earlier one's: exactly the chain
break. No bug: the frames were never committed, and recovery dropped them.

## 2. A lock is not a queue

What happened: in run.sh's busy demo (ch07-run-mac.txt), a process waiting 5 s for the writer lock logged
"begin write at 0 wal frames", although the holder had just committed 2 frames. The holder had committed, released
the writer lock, and at once taken it again to checkpoint when it closed (and restarted the WAL); the waiter,
polling with SQLite's growing delays (1, 2, 5, 10 ... 100 ms), only got the lock after that.
Cause: `try_lock` and retry is a poll, not a fair queue; a busy holder can take the lock again before a waiter's
next try. SQLite's busy handler has the same shape. Correct, but a writer that commits in a loop can starve waiters
for as long as it keeps going.

## 3. The seeded crash test's counts moved

What happened: the fault-injecting Vfs crash test (2,000 rounds, seeded) printed different counts after chapter 7's
changes (4482 recovered the last commit and 1518 the one in flight, against chapter 6's 4687 and 1313), still with
no committed transaction lost.
Cause: a checkpoint now writes and syncs the new WAL header itself, under the gate, instead of leaving it to the
next transaction's first frame; that adds operations, and the test crashes at a seeded operation number, so every
crash lands somewhere else. Every one of the 6,000 still recovered the last commit or the one in flight.
