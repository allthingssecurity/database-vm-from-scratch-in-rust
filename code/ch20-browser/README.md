# Chapter 20: In the browser

The chapter runs platodb in a browser tab. The same Rust code is built for `wasm32-unknown-unknown`, a WebAssembly
target with no operating system, into `platodb.wasm`; a dedicated worker loads it and gives it the database's files
on the Origin Private File System (OPFS), the private disk space a browser gives each site. The file format,
bytecode, verifier and SQL are the ones the native build uses, and the tests show it: the conformance suite prints
the native transcript byte for byte, and a file written natively, changed in a browser and exported is the file the
command line writes with the same changes.

What changed in platodb:

- **`platodb-web`** (new crate): `src/abi.rs`, the boundary with JavaScript (ten imported functions from a module
  `platodb`, the exports `pdb_buffer`, `pdb_request` and, with the feature `suite`, `pdb_suite`); `BrowserVfs`,
  platodb's `Vfs` on the worker's file handles; `BrowserHost`, the clock and seed from the page. `src/shell.rs`, the
  requests (`open`, `close`, `sql`, `kv`, `txn`, `check`) and their answers, which are what the command line prints;
  it is plain Rust and its tests run natively. Spec 13.1.4.
- **`platodb::script`**: the printing the CLI did (`statements`, `counts_line`, `check`, `wal_line`) moved here, so
  the CLI and the browser print the same bytes.
- **`platodb-store/src/lock.rs`**: the lock is tried before the clock is read; on wasm32-unknown-unknown
  `Instant::now()` panics (warstories-ch20.md).
- **`platodb-conformance`**: the suite runs on files given as a map (`Files`, `run_suite_in`), so a browser can fetch
  them over HTTP; `summary` prints the two lines every build prints.
- **`[profile.web]`** in `code/platodb/Cargo.toml`: release with `opt-level = "s"`, LTO, one codegen unit, strip.

Files here:

- `web/`: the pages. `worker.js` (the dedicated worker: loads the module, opens the files, the Web Lock, the
  BroadcastChannel to other tabs, the IndexedDB fallback in `idb.js`), `platodb.js` (what a page imports: `open`,
  `sql`, `kv`, `transaction`, `exportFile`, `importFile`, and the transaction builder), `index.html` and `app.js`
  (the demo: chapter 18's social app), `sw.js` (the service worker that keeps it working offline), `suite.html` and
  `suite-worker.js` (the conformance suite), `clean.html` (removes a test's databases first), `signature.sql`.
- `test/`: Playwright scripts. `serve.mjs` (a static server on 127.0.0.1), `browsers.mjs`, `suite.mjs`,
  `roundtrip.mjs`, `tabs.mjs`, `crash.mjs`, `offline.mjs`, `private.mjs`.
- `queries.sql` (six questions about the social data), `writes.sql` (an update, a delete, an insert), `signup.txt`
  (chapter 18's sign-up, five requests in one transaction).
- `install.sh`/`install.ps1` (Node.js packages and the browsers, once), `build.sh`/`build.ps1` (the workspace's
  tests and the two modules), `run.sh`/`run.ps1` (the chapter's story).

**Machine:** your own, any OS, with Rust 1.100.1 (`rustup target add wasm32-unknown-unknown`, which
`code/platodb/rust-toolchain.toml` asks for) and Node.js 22 or later. The browsers are Playwright's: Chromium,
Firefox and WebKit, headless. No timings: every number printed is a count.

## Run it

```
$ ./install.sh      # once: Playwright and its browsers (Windows: .\install.ps1)
$ ./build.sh        # all tests and the two modules (Windows: .\build.ps1)
$ ./run.sh          # the story (Windows: .\run.ps1)
```

`install.sh` installs the Node.js packages of `package-lock.json` (Playwright 1.65.2) and runs
`npx playwright install --with-deps chromium firefox webkit` (on Linux the
`--with-deps` part installs the browsers' system libraries with sudo; on a Linux machine without `node` it first
fetches the current Node.js LTS from nodejs.org).

`BROWSERS="chromium webkit"` picks browsers (all three by default), `WORK=DIR` the folder for the files (`work/`
here), `KILLS=N` the crash test's kills on OPFS (20), `IDB_KILLS=N` on the IndexedDB fallback (5), `PORT=N` the
server's port (8020).

What you should see, in order: the module sizes; the native answers to `queries.sql`, the scan, the writes and the
sign-up; then per browser: `39 files, 727 cases: all pass` and the native transcript's crc32c, `cmp` silent;
`exported 5636096 bytes` and one SHA-256 for the native `written.db` and every browser's export; in the two-tab
test `inserts that failed: A 0, B 0`, `tab A ran 101 requests for other tabs`, a refused third worker, `ok, 201
keys`, and after tab A closes `tab B: leader` and `ok, 251 keys`; in the crash tests `every acknowledged insert
present, every check ok` (the number of rows differs from run to run: the kills fall at random moments); offline,
`the same answer as online: true`; in a Firefox private window, the storage the worker chose (Firefox 159 gave
private windows OPFS) and, after a restart, `table "notes" does not exist`.

## The demo page

```
$ node test/serve.mjs          # http://127.0.0.1:8020/
```

after `./run.sh` (it makes `web/pkg/` and `work/native/social.db`). "Load social.db" imports the native file; the
buttons run chapter 18's signature query and sign-up (made with the builder), check the file and export it. Open a
second tab on the same address: the status line says which tab is the leader; close the leader's tab and the other
takes over. URL parameters: `name=` (the database, `social.db`), `store=idb` (the IndexedDB fallback), `sync=off`,
`sw=0` (no service worker). The server listens on 127.0.0.1 only: OPFS and service workers need a secure context,
which `localhost` and `127.0.0.1` are.

By hand, after `./build.sh`, with the server running, in a browser's console on the demo page:

```
const r = await db.sql("SELECT count(*) FROM users");
console.log(r.text);
await db.kv("get", "sessions", "Nv7xQ2mK9pLwR4tYc8bZ1a");
const bytes = await db.exportFile();
```

## Results

`results/raw/ch20-run-mac.txt` (macOS, Chromium and WebKit), `results/raw/ch20-run-db20.txt` (Linux VM, all three
browsers), `results/raw/ch20-build-mac.txt`, `results/raw/ch20-earlier-mac.txt`, `results/raw/ch20-trap-mac.txt`,
`results/raw/ch20-stale-mac.txt`.

## Tests that read other chapters' folders

At run time: none. `serve.mjs` serves `code/platodb/conformance/` (the suite's files) under `/conformance/`.
`web/signature.sql` and `signup.txt` are copies of chapter 18's (`code/ch18-cross-model/`), and the social example is
chapter 18's (`code/platodb/platodb/examples/social.rs`).
