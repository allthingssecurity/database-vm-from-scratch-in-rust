# Chapter 5: A B+tree

The chapter adds the B+tree to `platodb-store` (modules `node`, `btree`, `cursor`, `check`, and the free list in
`pager`): slotted leaf and interior pages, search, insert with leaf, interior and root splits, overflow pages for
long values, the free list, delete, cursors that seek and step both ways, and a checker for every rule of spec 4.4
to 4.6. The file header's offset 56 now holds the root page of the key-value tree. The `platodb` CLI gains `kv
put|get|del|scan` and `debug load|delete|sessions|blob|tree|check`.

**Machine:** your own (Linux, macOS or Windows). No lab VM. Every number `run.sh` prints is a count from a seeded
workload, so it is the same on every machine.

## Run it

Linux and macOS:

```
$ ./build.sh
$ ./run.sh
```

Windows (PowerShell):

```
> .\build.ps1
> .\run.ps1
```

`run.sh` writes its files to `work/` in this folder (about 400 MB, most of it the SQL for SQLite) and takes one to
two minutes. The SQLite part needs a `sqlite3` built with the `dbstat` table; set `SQLITE3` to its path (chapter
3's research notes build SQLite 3.54.1 from the amalgamation with `-DSQLITE_ENABLE_DBSTAT_VTAB`), or the part is
skipped. The last part needs `wasmtime` on the PATH.

## What you should see

`build.sh` passes 65 tests, among them a model test that runs 100,000 random operations against Rust's `BTreeMap`
and a test that damages pages and expects errors, not panics. `run.sh` shows a leaf page byte by byte, a tree of two
levels, a 100,000-byte value in 25 overflow pages that go to the free list when it is deleted, and a million
sessions: height 3 and 68.9% full leaves in random order, 99.0% in sorted order (50.0% with every split at the
middle), height 4 without short separators; 90% deleted leaves the leaves 7.3% full. The model test runs 2,000,000
operations. SQLite 3.54.1 with the same keys: 10,894 pages and depth 4. The file the wasm build writes is
identical to the native one.

## Results

`results/raw/ch05-*-mac.txt` (the author's Mac).
