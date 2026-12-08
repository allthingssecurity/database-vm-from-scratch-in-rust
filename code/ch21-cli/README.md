# Chapter 21: The library, the shell and releases

The chapter opens platodb to programs that are not written in Rust and to people at a terminal. One database file,
`shared.db`, is read and written through four doors: the `platodb` shell, a C program through the C ABI, a Python
script through the binding, and a browser tab (chapter 20's page) through export and import. Every door prints the
same answers, byte for byte. Then the file format's versions are tested, the database is dumped as SQL and read
back, and a release is packaged on this machine and checked for reproducible bytes. Nothing is published anywhere.

What changed in platodb:

- **`platodb/src/capi.rs`** (feature `capi`): the C ABI. `pdb_open`, `pdb_prepare`, `pdb_bind_*`, `pdb_step`,
  `pdb_column_*`, `pdb_finalize`, `pdb_close`, `pdb_exec`, `pdb_transaction`, `pdb_export`, `pdb_import`,
  `pdb_errmsg`, `pdb_sqlstate`, `pdb_version`, `pdb_abi_version`; SQLite's return codes. Spec 13.3.1.
- **`platodb/include/platodb.h`**: the header, written by cbindgen 0.29.4 from `capi.rs` with `cbindgen.toml`:
  `cbindgen --config cbindgen.toml --output include/platodb.h src/capi.rs` (in `code/platodb/platodb`).
- **`platodb/src/files.rs`**: `export` (a snapshot, the file a checkpoint would leave) and `import` (checked first).
  Spec 4.12.
- **`platodb/src/script.rs`**: `plain` (a value as text, for the shell's modes and `pdb_column_text`),
  `sql_literal`, `timestamp_text`.
- **`platodb-cli`**: `platodb shell [--mode MODE] [FILE]` (`src/shell.rs`, line editing with rustyline 19.0.0),
  `.dump` and `.import` (`src/dump.rs`), `platodb export FILE OUT`, `platodb import FILE FROM`, and
  `platodb debug version FILE READ WRITE`, which makes the files of spec 4.13's rules.
- **`platodb-store`**: a write to a file of a higher write version fails with SQLSTATE 25006.

Files here:

- `c/query.c` (statements from standard input, rows printed as the shell's `list` mode), `c/post.c` (one INSERT
  with four bound parameters).
- `python/platodb.py` (the binding, with ctypes: `connect`, `execute`, cursors, `transaction` with `sql`, `put` and
  `delete`, `export_file`, `import_file`), `python/query.py`, `python/signup.py` (chapter 18's sign-up as one
  transaction).
- `questions.sql` (chapter 20's `queries.sql` with a comment), `later.sql` (what C, Python and the browser wrote).
- `session.txt` and `cities.csv`: the shell session of section 21.6; `test/typed.py` types it into the shell on a
  pseudo-terminal.
- `test/browser.mjs`: the browser's door, with chapter 20's pages and Playwright helpers.
- `build.sh`/`build.ps1` (the workspace's tests, the C ABI's tests, the C library, the header check),
  `run.sh`/`run.ps1` (the chapter's story), `package.sh` (a release in `dist/`), `brew.sh` (the formula installed
  from a tap on this machine and removed again), `repro.sh` (the release built in another folder and compared).

**Machine:** your own Linux or macOS machine, with Rust 1.100.1 (`code/platodb/rust-toolchain.toml`), a C compiler
(`cc`), Python 3 and, for the browser part, Node.js 22 or later and chapter 20's browsers (`../ch20-browser/install.sh`).
`brew.sh` needs Homebrew. The `.ps1` forms are for Windows, where nothing of this chapter has run yet: Windows
builds come later. No timings: every number printed is a count, a size or a checksum.

## Run it

```
$ ./build.sh        # tests, the C library, the header check (Windows: .\build.ps1)
$ ./run.sh          # the story (Windows: .\run.ps1)
$ ./package.sh      # a release in dist/; nothing is uploaded
$ ./repro.sh        # after run.sh and package.sh: the same bytes from another folder?
```

`BROWSERS="chromium webkit"` picks browsers (all three by default; `none` skips the browser part), `PYTHON=...`
the Python 3 (`python3`), `CC=...` the C compiler (`cc`), `WORK=DIR` the folder for the files (`work/` here),
`PORT=N` the browser test's server port (8021).

What you should see from `run.sh`, in order: the library's two files and its ABI version; the answers to
`questions.sql` from the shell, then "C and Python: the shell's answers, byte for byte"; C's post ("2 changes") and
Python's sign-up ("6 changes"), and the three doors agreeing on `later.sql`; each browser importing the file,
answering as `platodb sql` does, writing and exporting, and the exported file asked by the shell, C and Python;
three equal SHA-256 lines (the same write made natively and in each browser); `future.db` refused by every door
with the same sentence and `readonly.db` read but not written (25006); the dump, its restore, the same dump and
answers from the restored file, and different file bytes.

## More commands

The shell, by hand, on the file `run.sh` made:

```
../platodb/target/release/platodb shell work/shared.db
```

Type `.help`. On a terminal the results print as tables; `.mode list`, `csv`, `line` and `rows` change that. The
history is in `~/.platodb_history` (`PLATODB_HISTORY=FILE` puts it elsewhere). A script through a pipe prints what
`platodb sql` prints: `platodb shell work/shared.db < questions.sql`.

The section 21.6 session, typed on a pseudo-terminal (Linux or macOS):

```
H=$PWD; mkdir -p /tmp/s && cp work/social.db /tmp/s/shared.db && cp cities.csv /tmp/s/
cd /tmp/s && PLATODB_HISTORY=/tmp/s/history python3 "$H/test/typed.py" \
  "$H/session.txt" "$H/../platodb/target/release/platodb" shell shared.db
```

The C programs against the static library, by hand (macOS: `-liconv`; Linux: `-lgcc_s -lutil -lrt -lpthread -lm
-ldl`, what `cargo rustc ... -- --print native-static-libs` lists):

```
cc -O2 -I ../platodb/platodb/include c/query.c \
  ../platodb/target/release/libplatodb.a -liconv -o query
echo "SELECT count(*) FROM users;" | ./query work/shared.db
```

Python, with the shared library named by `PLATODB_LIB` (or found in `../lib` next to `platodb.py`, as in the
release archive; on Linux the file is `libplatodb.so`):

```
PLATODB_LIB=../platodb/target/release/libplatodb.dylib python3 -c '
import sys; sys.path.insert(0, "python"); import platodb
with platodb.connect("work/shared.db") as db:
    print(db.execute("SELECT name FROM users WHERE id = $1", [4242]).fetchall())'
```

Export, import and the versions:

```
../platodb/target/release/platodb export work/shared.db /tmp/copy.db
../platodb/target/release/platodb import /tmp/new.db /tmp/copy.db
../platodb/target/release/platodb debug version /tmp/new.db 1 2   # read-only
```

The Homebrew formula from `package.sh`, installed from a tap on this machine and removed again (it changes nothing
else in Homebrew):

```
./brew.sh
```

The header against cbindgen's output (`build.sh` does this when `cbindgen` is on the PATH):

```
cargo install cbindgen --version 0.29.4 --locked
```

## Tests that read other chapters' folders

- `test/browser.mjs` imports `../ch20-browser/test/serve.mjs` and `../ch20-browser/test/browsers.mjs`, serves
  `../ch20-browser/web/` (chapter 20's page and worker) and uses `../ch20-browser/node_modules` (Playwright).
- `run.sh` and `run.ps1` write the browser module to `../ch20-browser/web/pkg/platodb.wasm` and run `npm ci` in
  `../ch20-browser` when its `node_modules` is missing.
- `package.sh` packs `../ch20-browser/web/platodb.js`, `worker.js` and `idb.js` into the npm package.
- `questions.sql` is a copy of `../ch20-browser/queries.sql` (plus a comment); the social example is chapter 18's
  (`code/platodb/platodb/examples/social.rs`).
