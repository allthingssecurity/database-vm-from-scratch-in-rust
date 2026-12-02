# Chapter 2: The lab

The chapter installs Rust 1.100.1 with rustup (plus the `wasm32-unknown-unknown` and `wasm32-wasip2` targets and
the wasmtime CLI), creates the platodb workspace (`code/platodb`, one crate: `platodb-cli`, binary `platodb`) and
runs `platodb --version` natively and as WebAssembly. It also sets up the optional measuring VM on Google Cloud
(`code/lab`).

**Machine:** your own (Linux, macOS or Windows). `vm-check.sh` and `lazyinit.sh` run on a lab VM made with
`code/lab/ssd-vm.sh` and `code/lab/setup-vm.sh` (n2-standard-2 + Local SSD, about $0.14 an hour).

## Run it

Linux and macOS:

```
$ ./build.sh
$ ./run.sh
```

Windows (PowerShell, with the MSVC build tools):

```
> .\build.ps1
> .\run.ps1
```

`run.sh` skips the wasm part if `wasmtime` is not on the PATH. On the lab VM, after
`code/lab/push.sh VM platodb ch02-lab`: `./vm-check.sh` (versions, the SSD, an fdatasync check; a few seconds).
`lazyinit.sh` ERASES /mnt/ssd: it remakes the file system and watches ext4 initialise it.

## What you should see

`build.sh` passes 5 tests (3 unit, 2 that run the binary). `run.sh` prints `platodb 0.1.0` natively and under
wasmtime 51.0.0, the usage line, and `exit status 2` for an unknown argument. `vm-check.sh` prints PostgreSQL
19.0 and SQLite 3.54.1, `write back` for the SSD's cache, and two fio runs: about 3,400 writes/s with one journal
commit per fdatasync on a fallocated file, about 10,000/s with none once the blocks are written.

## Results

`results/raw/ch02-*-mac.txt` (the author's Mac), `ch02-*-db1.txt` (n2-standard-2), CI: `ch02-ci-*.txt`.
