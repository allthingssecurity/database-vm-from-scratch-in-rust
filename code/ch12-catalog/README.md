# Chapter 12: The catalog and the first front end: key-value

The chapter gives platodb's trees names. The **catalog**, the tree whose root the file header names at offset
40, maps each keyspace's name to its root page and its **schema** (the types of its key's parts and of its value's
columns): `('keyspace', NAME) -> (root, key types, value types)`, beside chapter 11's stored programs
(`platodb-store/src/catalog.rs`, spec 5.1). Cursors name keyspaces, and the VM looks the names up when a
transaction begins; a missing one is error 42P01 at `open`. The catalog is a keyspace programs can read and none
can write (42501, from the verifier). The new crate `platodb` is the library: `Database` and `Statement`, with
`open`, `prepare`, `bind`, `step`, `column`, `finalize`, `close` and `exec`, and the **key-value front end**
(`platodb/src/kv.rs`), which compiles `get`, `put`, `del`, `scan` and batches into verified programs. The Rust
builder (`Kv::get("sessions")`) and the text form (`get sessions 'Qa'`) give the same request and the same bytes.

New commands: `platodb keyspace create FILE NAME key=TYPE,... [value=TYPE,...]`, `platodb keyspace drop FILE NAME`,
`platodb keyspaces FILE`, `platodb catalog FILE`, `platodb explain FILE REQUEST...`, and `platodb kv OP FILE
KEYSPACE ...` for a keyspace of the file (chapter 5's `platodb kv OP FILE KEY ...` still works on the `kv` tree).
The conformance suite gains `kv/*.kv` scripts: 75 commands with their exact output.

Files here: `run.sh`/`run.ps1` (the chapter's story), `build.sh`/`build.ps1` (all tests), `catalog.pasm` (a
program that tries to write the catalog), `sqlite.sql` (the same two keyspaces as SQLite `WITHOUT ROWID` tables).
The sessions app is `platodb/platodb/examples/sessions.rs` (`cargo run --example sessions`).

**Machine:** your own, any OS. No timings: every number printed is a count.

## Run it

```
$ ./build.sh        # all tests (Windows: .\build.ps1)
$ ./run.sh          # the story, native and wasm32-wasip2 (Windows: .\run.ps1)
```

With `SQLITE3=/path/to/sqlite3` set, `run.sh` also runs `sqlite.sql` (3.54.1 was used for the book).

By hand, from `code/platodb` after `cargo build --release` (`P=target/release/platodb`):

```
$ $P init s.db
$ $P keyspace create s.db sessions key=text value=int,timestamp
$ $P keyspace create s.db user_sessions key=int,text
$ $P kv batch s.db put sessions "'Qa'" 42 ts:1796515200000000 \; put user_sessions 42 "'Qa'"
$ $P kv get s.db sessions "'Qa'"
$ $P kv scan s.db user_sessions prefix 42
$ $P kv scan s.db sessions from "'Q'" limit 3
$ $P explain s.db get sessions
$ $P catalog s.db && $P keyspaces s.db && $P check s.db
$ $P keyspace drop s.db user_sessions
$ cargo run --release --example sessions app.db
```

PowerShell: the batch separator is `';'` instead of `\;`, and quoted literals are written `"'Qa'"` as in bash.

## What you should see

Two keyspaces in the catalog with root pages 2 and 3; a `get` that compiles to 9 instructions (SQLite's `EXPLAIN`
of the same lookup on a `WITHOUT ROWID` table has 13); `catalog.pasm` rejected with 42501; dropping
`user_sessions` leaves 1 free page. The sessions app: a batch of 100 sessions is one program of 604 instructions
and 500 parameters; 1,000 sessions in 10 runs of it; user 38 has 14 sessions; the stored `expire` program removes
484 sessions from both keyspaces (968 changes) at 2026-12-17; 516 are left. The native and wasm32-wasip2 builds
print the same 82 lines. The conformance suite: 17 files, 193 cases, all pass, transcript of 482 lines with
CRC32C `7236b85a` on both builds.

## Results

`results/raw/ch12-*-mac.txt` (the author's Mac): `ch12-run-mac.txt` (run.sh), `ch12-build-mac.txt` (fmt, clippy,
tests), `ch12-verdicts-mac.txt` (chapter 11's verdicts on this build: 192 damaged programs load instead of 177),
`ch12-earlier-mac.txt` (the earlier chapters' `run.sh` on this build).
