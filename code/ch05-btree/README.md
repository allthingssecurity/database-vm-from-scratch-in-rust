# Chapter 5: A B+tree

The chapter adds the B+tree to `platodb-store` (modules `node`, `btree`, `cursor`, `check`, and the free list in
`pager`): slotted leaf and interior pages, search, insert with leaf, interior and root splits, overflow pages for
long values, the free list, delete, cursors that seek and step both ways, and a checker for every rule of spec 4.4
to 4.6. The file header's offset 56 now holds the root page of the key-value tree. The `platodb` CLI gains `kv
put|get|del|scan` and `debug load|delete|sessions|blob|tree|check`.

**Machine:** your own (Linux or macOS; Windows comes later). No lab VM. Every number `run.sh` prints is a count from a seeded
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

## The commands one by one

The chapter shows five of these; `run.sh` runs all of them in this order. Build first (`./build.sh`), then work in
`work/` with `P=../../platodb/target/release/platodb` (PowerShell: `$P = "..\..\platodb\target\release\platodb.exe"`
and `& $P` for `$P`).

The kv commands and one leaf page (sections 5.2 and 5.7):

```
$P init kv.db
$P kv put kv.db 2 20; $P kv put kv.db 1 10 "'one'"; $P kv put kv.db 3 30   # three puts, out of order
$P kv get kv.db 1                              # (10, 'one')
$P kv scan kv.db                               # all three keys, in order
$P kv scan kv.db from=2 reverse=yes            # keys >= 2, backwards
$P kv del kv.db 2
$P kv scan kv.db                               # two keys left
$P init leaf.db                                # the same three puts into leaf.db, then:
$P debug dump leaf.db 4096 32                  # page 1: header and slots
$P debug dump leaf.db 8160 32                  # page 1: the cells at its end (conformance/store/leaf.txt)
```

Short separators in a small tree (section 5.4):

```
$P init small.db
$P debug load small.db 400                     # 400 sessions, random order, seed 1: 9 pages
$P debug tree small.db show=2                  # two levels, separators like '7dz'..
```

Overflow pages and the free list (section 5.5):

```
$P init blob.db
$P kv put blob.db alice 1
$P debug blob blob.db photo 100000             # a 100,005-byte row: 25 overflow pages
$P kv scan blob.db
$P debug check blob.db                         # 1 tree, 25 overflow, 0 free
$P kv del blob.db photo
$P debug check blob.db                         # 25 free; the file stays at 27 pages
$P debug blob blob.db photo2 20000
$P debug check blob.db                         # 5 overflow, 20 free
```

A million sessions, four ways, and 90% deleted (sections 5.6 and 5.9):

```
$P init random.db && $P debug load random.db 1000000              # random order
$P debug tree random.db; $P debug check random.db                 # height 3, leaves 68.9% full
$P init full-seps.db && $P debug load full-seps.db 1000000 truncate=no    # no suffix truncation: height 4
$P debug tree full-seps.db
$P init sorted.db && $P debug load sorted.db 1000000 order=sorted          # append split: 99.0% full
$P debug tree sorted.db
$P init half.db && $P debug load half.db 1000000 order=sorted split=half   # middle split: 50.0% full
$P debug tree half.db
cp random.db deleted.db
$P debug delete deleted.db 1000000 90          # 899,975 deleted; leaves 7.3% full
$P debug tree deleted.db; $P debug check deleted.db
$P debug load deleted.db 500000 seed=2         # 500,000 more: the file does not grow
$P debug tree deleted.db; $P debug check deleted.db
```

The model test and the damaged-page test (section 5.8), from `code/platodb`:

```
PLATODB_OPS=2000000 cargo test -q --release -p platodb-store --test model -- --nocapture random
cargo test -q --release -p platodb-store --test damaged -- --nocapture
```

SQLite with the same keys (section 5.9), with `SQ` set to a `sqlite3` built with `dbstat`:

```
$P debug sessions 1000000 > random.sql
$SQ sq-random.db "CREATE TABLE sessions(token TEXT PRIMARY KEY, user INTEGER, expires INTEGER) WITHOUT ROWID;"
$SQ sq-random.db < random.sql
$SQ sq-random.db < ../dbstat.sql               # pages, cells, fill and depth per b-tree
```

`run.sh` repeats this for sorted order (`debug sessions 1000000 order=sorted`), for a rowid table with a `UNIQUE`
token, for 90% deleted (`debug sessions 1000000 delete=90`), and for one 100,000-byte value. PowerShell's `<` does
not redirect input, so `run.ps1` uses `& $SQ sq-random.db '.read random.sql'` instead.

The same file from the wasm build (section 5.9): `run.sh` builds `interchange.db` natively (20,000 sessions, half
deleted, a 100,000-byte value) and `wasm-tree.db` with `wasmtime run --dir . platodb.wasm ...`, then `cmp`s them.
