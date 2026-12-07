# Chapter 3: Values, keys and pages

The chapter adds the `platodb-format` crate (values, the row encoding, the order-preserving key encoding, the file
header on page 0, the 16-byte page header and a hand-written CRC32C) and gives the `platodb` binary `init`,
`inspect` and the `debug` tools (`key`, `decode`, `sort`, `row`, `crc32c`, `dump`, `flip`). The key encoding
vectors every implementation must reproduce are in `code/platodb/conformance/format/keys.txt`.

**Machine:** your own (Linux or macOS; Windows comes later). No lab VM.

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

`run.sh` writes its files to `work/` in this folder. It skips the wasm part if `wasmtime` is not on the PATH.

## What you should see

`build.sh` passes 37 tests. `run.sh` creates `new.db` (one page of 4096 bytes, header CRC32C `0xda184b26`), prints
its header and first 64 bytes, encodes keys and a row, sorts values by their key bytes (`-0.0` and `0.0` share one
key; `nan` sorts after `inf`), shows `inspect` rejecting a header with one flipped bit (exit status 1), runs the key
property tests with a million cases each, and, with wasmtime, shows that the wasm build writes the same bytes.

## The commands one by one

The chapter quotes `run.sh`'s output a step at a time. To type the steps yourself, or try values of your own,
build once (`./build.sh`) and put `code/platodb/target/debug` on your PATH. From `code/platodb`, in bash or zsh:

```
$ export PATH="$PWD/target/debug:$PATH"
```

In PowerShell:

```
> $env:PATH = "$PWD\target\debug;$env:PATH"
```

Or write `cargo run -q -p platodb-cli --` in place of `platodb`. Then work in `code/ch03-format/work` (run.sh
creates it). Arguments are platodb literals: numbers, `NULL`, `true`, quoted text (`'it''s'`), `x'00ff'` for
bytes, `ts:` for a timestamp in microseconds, and the prefixes `desc:` and `nocase:`; a bare word is text.

A new database file (section 3.8): `init` writes page 0 and nothing else, `inspect` prints the header field by
field, `debug dump` prints its first 64 bytes.

```
$ platodb init new.db
$ platodb inspect new.db
$ platodb debug dump new.db 0 64
```

Keys (sections 3.3, 3.4 and 3.6): one key taken apart and decoded; thirteen values sorted by their key bytes;
four descending strings; `B a _ Z` as BINARY text, then with NOCASE.

```
$ platodb debug key 42 Pune desc:ts:0 NULL
$ platodb debug decode 152a3050756e650001cd7fffffffffffffff01
$ platodb debug sort 10 -3 2.5 NULL Pune nan -0.0 0.0 inf -inf "x'00'" true ts:5
$ platodb debug sort "desc:'a'" "desc:'a\x00'" "desc:'b'" "desc:''"
$ platodb debug sort B a _ Z
$ platodb debug sort nocase:B nocase:a _ nocase:Z
```

A row, then four damaged keys (section 3.7, `results/raw/ch03-errors-mac.txt`); the decoder reports a
non-canonical integer, a bad escape, an unknown type tag and a truncated string, each with its offset.

```
$ platodb debug row 42 Ada NULL 1.5 -0.0
$ platodb debug decode 15002a
$ platodb debug decode 30610002
$ platodb debug decode 5f
$ platodb debug decode 152a30
```

Checksums (section 3.9): the CRC catalogues' check value, then one flipped bit in the low byte of the page count,
which `inspect` must refuse.

```
$ platodb debug crc32c 123456789
$ cp new.db bad.db
$ platodb debug flip bad.db 28
$ platodb inspect bad.db || echo "exit status $?"
```

In PowerShell: `Copy-Item new.db bad.db`, the same two `platodb` commands, then `$LASTEXITCODE`.

The key-order property tests with a million cases each (section 3.5; plain `cargo test` runs 200,000 and
100,000), from `code/platodb`:

```
$ PLATODB_CASES=1000000 cargo test -q --release --locked -p platodb-format \
  --test keys -- --nocapture --test-threads 1
```

The same file from the WebAssembly build (section 3.10): build it in `code/platodb` with
`cargo build --locked -p platodb-cli --target wasm32-wasip2`, then in `code/ch03-format/work`:

```
$ wasmtime run --dir . ../../platodb/target/wasm32-wasip2/debug/platodb.wasm init wasm.db
$ cmp new.db wasm.db && echo "new.db and wasm.db are identical"
```

The SQLite comparisons (a SQLite 3.54.1 shell, `results/raw/ch03-sqlite-mac.txt`): a fresh file's header, whose
page size at offset 16 is big-endian; NOCASE folding down; NULL last in a descending sort; NaN turned into NULL
and `-0.0 = 0.0`.

```
$ sqlite3 sq.db "PRAGMA application_id = 1; CREATE TABLE t(x)"
$ xxd -l 100 sq.db
$ sqlite3 :memory: "SELECT sqlite_version(), 'A' < '_', 'A' < '_' COLLATE NOCASE"
$ sqlite3 :memory: "SELECT quote(x) FROM (SELECT 1 AS x UNION ALL SELECT NULL UNION ALL SELECT 2) ORDER BY x DESC"
$ sqlite3 :memory: "SELECT quote(9e999 - 9e999), -0.0 = 0.0"
```

## Results

`results/raw/ch03-*-mac.txt` (the author's Mac).
