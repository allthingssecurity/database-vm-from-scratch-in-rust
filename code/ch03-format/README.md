# Chapter 3: Values, keys and pages

The chapter adds the `platodb-format` crate (values, the row encoding, the order-preserving key encoding, the file
header on page 0, the 16-byte page header and a hand-written CRC32C) and gives the `platodb` binary `init`,
`inspect` and the `debug` tools (`key`, `decode`, `sort`, `row`, `crc32c`, `dump`, `flip`). The key encoding
vectors every implementation must reproduce are in `code/platodb/conformance/format/keys.txt`.

**Machine:** your own (Linux, macOS or Windows). No lab VM.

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

## Results

`results/raw/ch03-*-mac.txt` (the author's Mac).
