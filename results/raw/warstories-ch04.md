# War stories, chapter 4

## 1. 2Q, the scan-resistant policy, lost 11 points to scans (Mac, 2026-12-02)

What happened: `platodb debug cache big.db frames=2000 lookups=200000 scans=100` (10,000 pages, a full scan after
every 2,000 Zipf lookups) dropped LRU and CLOCK from 76.29% / 75.47% to 62.52% each, as expected for LRU, but 2Q
also fell, from 78.51% to 67.47% (ch04-run-mac.txt). 2Q's A1in queue exists to keep once-read pages out of Am.

Cause, proved (ch04-2q-ghosts-mac.txt, a throwaway build that counted promotions from A1out to Am): 7,758
promotions without scans, 13,849 with scans, 7,766 with scans read once. A1out holds the numbers of the last 1,000
pages that left A1in (Kout = 50% of 2,000 frames). When the scan reaches a page whose number is still in A1out, 2Q
treats the scan's read as the second access it was waiting for and promotes the page into Am, evicting a hot
page. The paper's tuning assumes references, not sequential sweeps.

Fix: a read-once access path (`Pager::get_once`, policy method `loaded_once`), the counterpart of PostgreSQL's
buffer ring for scans of tables larger than NBuffers/4 (heapam.c, REL_19_0). With it all three policies return to
their no-scan hit rates within 0.06 points.

## 2. CLOCK ignored the read-once hint (Mac, 2026-12-02)

What happened: the first `loaded_once` for CLOCK only cleared the frame's reference bit. LRU and 2Q recovered with
the hint; CLOCK gave exactly the same result as without it, 125,033 hits, 62.52% (ch04-clock-hand-mac.txt, run 1).

Cause: the bit is only looked at when the hand reaches the frame, and the hand had already advanced past it. Each
of the scan's 10,000 loads needs a victim, the hand advances at least one frame per victim, so over one scan it
goes round the 2,000-frame clock at least five times, clearing every hot page's bit and evicting them as it meets
them clear. Fix: `loaded_once` also sets the hand to the frame, so the next victim search finds it first and the
scan cycles through a single frame (run 2: 75.53%, against 75.47% without scans). A unit test
(`a_read_once_scan_reuses_one_frame`) now checks that every victim during a read-once scan is the same frame, for
all three policies.

## 3. A Zipf workload that would have differed by OS (Mac, 2026-12-02)

The first workload used Zipf with exponent 0.99 (`f64::powf`). Rust's `powf` calls the platform's math library,
whose rounding is not specified to the last bit, so the cumulative distribution, and through it the sampled pages
and the hit counts, could differ between Linux, macOS, Windows and wasm. Not observed (CI has not run); avoided by
using exponent 1, whose weights 1/(k+1) are single IEEE 754 divisions and identical everywhere. The CLI test
`grow_and_measure_the_pool` pins exact hit counts, so a difference would show on the CI matrix.
