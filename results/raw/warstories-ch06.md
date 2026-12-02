# War stories, chapter 6

## 1. Without the CRC chain, a crash commits another writer's leftovers

What happened: in a throwaway build, `frame_crc` ignored the previous frame's CRC (each frame checked on its own,
with salt and frame number). The crash test on the fault-injecting Vfs passed 300 rounds (900 crashes). With 20,000
rounds it failed at crash 3,033: "page 15: used twice" (results/raw/ch06-unchained-mac.txt).
Cause, proved with a throwaway diagnostic that compared every WAL frame of the crash image with the files at the
start of the last writer's life: that writer wrote frames 20-23; frames 24 (page 11) and 25 (page 0, commit 28) were
on disk before it started (left by an earlier writer whose transaction a crash cut off; the scan after that crash
stopped before them, since the last writer began at frame 20). Same salt, right frame numbers, valid per-frame CRCs:
the scan accepted them and frame 25's commit marker. With the chain, frame 24's CRC depends on the old frame 23 and
the scan stops. SQLite's WAL checksum is cumulative for the same reason. The chained build passes 2,000 rounds
(6,000 crashes) on the Mac and on db1 with identical counts.

## 2. Two kills in three hit a commit that was already on disk

What happened: in the kill -9 loop on the Mac, 344 of 500 kills found the file one transaction ahead of what the
writer had reported (db1: 174 of 500) (ch06-run-mac.txt, ch06-run-db1.txt).
Cause: a commit's time is almost all the sync (F_FULLFSYNC, ~3.5 ms on the Mac); the commit frame was written before
the sync, so it is in the OS cache when SIGKILL arrives during the sync, and survives. Correct behaviour (spec 12.4
allows the in-flight commit), and the reason kill -9 cannot test power loss: chapter 8 (dm-flakey, dm-log-writes).

## 3. A broken chain in a real kill: a page written twice in place

What happened: after kill 500 on the Mac, the scan stopped at frame 94 ("fails the crc chain") while frames 90-93
were valid (ch06-wal-mac.txt). Recomputing every frame's CRC from the stored CRC of the frame before it
(ch06-chain-mac.txt): frames 95-114 chain correctly from their stored predecessors; only 94 does not chain from 93.
Cause: the writer had written page 311 again over its own uncommitted frame 94 (section 6.4) after the frame's CRC
was computed; the chain is recomputed only at commit, and it was killed first. (The other explanation, leftovers of
an earlier writer, would need an earlier writer to have produced different bytes for the same deterministic
transaction from the same committed state.)

## 4. Close after an auto-checkpoint left the old WAL readable

What happened: the first run of run.sh printed "big.db: wal 15393 frames, 1 commits, seq 0" after a `debug load`
that had committed, auto-checkpointed and closed (ch06-run-first-mac.txt). The data was right; the next open
re-scanned 15,393 frames that were already in the database file.
Cause: the auto-checkpoint restarts the WAL lazily (the new header is written before the next frame); close then
found no committed frames and returned without writing the new header, so the old generation stayed valid on disk.
Fix: close writes and syncs the owed header and cuts the WAL to it. Replaying the old frames was harmless (same
pages), but it would have made every open after a big load scan the whole old WAL.

## 5. db1: commits get faster once the WAL is reused (not yet traced)

What happened: on db1 (Local SSD, ext4), 2,000 one-row commits ran at 2,202/s (platodb) and 2,268/s (SQLite 3.54.1,
WAL, synchronous=FULL); with 10,000 commits, 5,011/s and 3,704/s (ch06-bench-db1.txt, ch06-bench10k-db1.txt). An
8 KiB write + fdatasync over written blocks does 9,719/s on this disk type (chapter 2).
Likely cause, consistent with chapter 2's war story 1 but NOT yet proved here: commits that grow the WAL change
metadata, and fdatasync then commits the ext4 journal. platodb's first 1,000 frames grow the WAL, later generations
overwrite it. Chapter 8 should count jbd2 commits (/proc/fs/jbd2) and strace -T both databases.
