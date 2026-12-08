# War stories, chapter 20

## The suite trapped in the browser on its first page lock

What happened: the first run of the conformance suite in Chromium (`platodb-suite.wasm`, wasm32-unknown-unknown)
stopped before its first case with `RuntimeError: unreachable`. The worker's console had one line before it:
`panicked at .../library/std/src/sys/time/unsupported.rs:13:9: time not implemented on this platform`.

Evidence: results/raw/ch20-trap-mac.txt. The same suite passed natively and under wasmtime (wasm32-wasip2), which
has a clock.

Cause: `lock::take` (platodb-store/src/lock.rs), which every open goes through, read `Instant::now()` before its
first try, to know when to give up waiting. On wasm32-unknown-unknown the standard library has no clock and
`Instant::now()` panics; the panic became a trap (`unreachable`) because a wasm module has nowhere to unwind to. The
browser target has no locks to wait for at all, so the clock was never needed there.

Fix: try the lock first and read the clock only when the first try failed. On the browser the first try always
succeeds (`BrowserVfs` has no locks), so the clock is never read. The spec (13.2.3) now says no part of platodb other
than the host may read a clock. Lesson: on wasm32-unknown-unknown, "std compiles" does not mean "std works"; time,
threads and files compile and panic when called.

## WebKit refuses a second handle with a different error

What happened: in the two-tab test, after tab A closed, tab B's worker in WebKit failed to become the leader: its
`createSyncAccessHandle` threw `InvalidStateError: The object is in an invalid state.` Chromium in the same test
retried and went on.

Evidence: the third-worker line of the tab test (ch20-run-mac.txt): Chromium `NoModificationAllowedError: ...
Access Handles cannot be created if there is another open Access Handle ...`, WebKit 27.2 `InvalidStateError`.

Cause: the worker retried only on `NoModificationAllowedError`, the name the File System Standard gives for a file
that already has an exclusive handle. The lock is released when the old worker ends, but the handles of a closing
worker may still be open for a moment, and WebKit reports that state with another name.

Fix: retry on both names, up to 50 times 100 ms, and count the retries in the worker's status. In the runs that
followed the new leader needed 0 retries in both browsers; the retry stays for a slow machine. Lesson: test the
error path in every engine; error names are where browsers differ most.

## The same request, a different answer: `txn` in the browser

What happened: the round-trip test compared every answer from the browser with the command line's, byte for byte,
and the sign-up transaction differed: the browser's shell printed its own summary line where `platodb txn` prints
`committed 5 requests as one transaction: 6 changes, 38 instructions`.

Cause: the browser shell had been written beside the CLI, with its own printing. Two programs that print "the same
thing" drift.

Fix: the printing moved into the `platodb` crate (`script::counts_line`, `statements`, `check`, `wal_line`), and
both the CLI and the browser shell call it. Chapter 18's sign-up and all of `queries.sql` now print the same bytes
in both, which the test checks with `cmp`.

## WebKit remembered the last run's table

What happened: on a second run of the whole chapter on the Mac, the two-tab test in WebKit failed at its first
statement with `error 42P07: table "t" already exists`, though every test starts a fresh Playwright profile in a
folder it has just deleted. Chromium, in the same run, started empty.

Evidence: results/raw/ch20-stale-mac.txt (the WebKit part of that run).

Cause: on macOS, Playwright's WebKit keeps a site's website data, OPFS included, under
`~/Library/WebKit/org.webkit.Playwright/WebsiteData/`, not in the profile folder, so a "fresh" profile still sees the
files of `http://127.0.0.1:8020` from the run before.

Fix: each test first opens `clean.html`, which removes its database files from OPFS and IndexedDB. Lesson: a fresh
profile is a claim about the browser, and the test checks it.

## Firefox would not start on the Mac

What happened: Playwright's Firefox 159 (firefox-1572) failed to launch on the Mac with `Could not find profile
folder.`, headless or not, with a persistent profile or without.

Fix: none on the Mac; every Firefox result in the chapter comes from a Linux VM (db20, e2-standard-4), where the
same tests run in all three browsers. The chapter's Tested-on line says which browser ran where.

## The private window that had OPFS

What happened: the IndexedDB fallback was built for Firefox's private windows, which research (facts.md 7a) said have
no OPFS: `getDirectory()` throws SecurityError. The test that opens Firefox 159 with every window private printed
`navigator.storage.getDirectory(): OPFS is there`, and the worker chose OPFS.

Evidence: the private-window part of ch20-run-db20.txt; after a restart on the same profile, `error 42P01: table
"notes" does not exist`, so the window was private and its files went with it.

Cause: Firefox has been adding encrypted OPFS for private windows during 2026 (bug 1975760, parts landed May to
August). The fact was true when it was written and stopped being true before the chapter was.

Fix: none needed in the code, which asks the browser rather than guessing from its name. The test now checks what
private means (the data is gone after a restart), the fallback is tested by asking for it (`?store=idb`), and the
chapter states what the run showed. Lesson: detect features, never browsers.

## Offline, except for one request

What happened: the offline test turned Playwright's network off, reloaded the page and fetched a file that only the
server has. Chromium and WebKit failed the fetch; Firefox printed `a request the cache cannot answer reached`.

Evidence: results/raw/ch20-offline1-db20.txt.

Cause: Firefox's offline emulation did not stop a request to 127.0.0.1 from the service worker. The page still
answered from its copies, so the test would have passed while proving less than it said.

Fix: the test also stops the server before the reload. Now the probe fails in all three browsers and the answer
still comes.

## From the field: Notion's corrupted rows (research/facts.md, 7b)

Notion moved its web client's cache to SQLite in WebAssembly on OPFS. With the `opfs` VFS and several tabs open, it
saw "multiple rows with the same ID but different content": several tabs writing one file through their own
connections. Their fix: the `opfs-sahpool` VFS, one dedicated worker per tab, one "active tab" that runs every
query, each tab holding an "infinitely-open Web Lock", and a SharedWorker that routes queries to the active tab.
platodb's design is the same idea with a BroadcastChannel in place of the SharedWorker.
