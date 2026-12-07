# Chapter 2: The lab

The chapter installs Rust 1.100.1 with rustup (plus the `wasm32-unknown-unknown` and `wasm32-wasip2` targets and
the wasmtime CLI), creates the platodb workspace (`code/platodb`, one crate: `platodb-cli`, binary `platodb`) and
runs `platodb --version` natively and as WebAssembly. It also sets up the optional measuring VM on Google Cloud
(`code/lab`).

**Machine:** your own (Linux or macOS; Windows comes later). `vm-check.sh` and `lazyinit.sh` run on a lab VM made with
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

## The commands one by one

The chapter shows the install commands and a few runs; here is every command behind them, grouped by what it is
for. Outputs are in `results/raw/` under the file named with each group.

Install, on Linux and macOS (section 2.2; plus a C linker: `xcode-select --install` on macOS, `build-essential`
on Ubuntu or Debian). The second line checks wasmtime before you open a new terminal
(`ch02-wasmtime-mac.txt`):

```
$ curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
$ curl https://wasmtime.dev/install.sh -sSf | bash -s -- --version v51.0.0
$ ~/.wasmtime/bin/wasmtime --version
```

Install, on Windows (PowerShell): the Visual Studio build tools (with a Visual Studio licence, `BuildTools` in
place of `Community`), rustup (on ARM, `aarch64-pc-windows-msvc` in the address), wasmtime:

```
> winget install --id Microsoft.VisualStudio.2022.Community --source winget --force --override "--add Microsoft.VisualStudio.Component.VC.Tools.x86.x64 --add Microsoft.VisualStudio.Component.VC.Tools.ARM64 --add Microsoft.VisualStudio.Component.Windows11SDK.22621 --addProductLang En-us"
> Invoke-WebRequest https://static.rust-lang.org/rustup/dist/x86_64-pc-windows-msvc/rustup-init.exe -OutFile rustup-init.exe
> .\rustup-init.exe
> Invoke-WebRequest https://github.com/bytecodealliance/wasmtime/releases/download/v51.0.0/wasmtime-v51.0.0-x86_64-windows.msi -OutFile wasmtime.msi
> msiexec /i wasmtime.msi
```

The pinned toolchain (section 2.3): the first rustup or cargo command in `code/platodb` installs what
`rust-toolchain.toml` names (`ch02-toolchain-mac.txt`). With `RUSTUP_AUTO_INSTALL=0`, the second line does it
instead:

```
$ cd code/platodb
$ rustup --version
$ rustup toolchain install
```

A lock file for a new workspace (section 2.4, `ch02-lockfile-mac.txt`), in `code/platodb`:

```
$ cargo generate-lockfile
```

Three release builds, their sizes and first eight bytes, and the hash compared across machines (section 2.6,
`ch02-wasm-mac.txt`, `ch02-wasm-hash-mac.txt`; on Linux, `sha256sum` in place of `shasum -a 256`; in PowerShell,
`Format-Hex` in place of `od`), in `code/platodb`:

```
$ cargo build --release --locked -p platodb-cli --target wasm32-wasip2
$ cargo build --release --locked -p platodb-cli --target wasm32-unknown-unknown
$ cargo build --release --locked -p platodb-cli
$ wc -c target/release/platodb target/*/release/platodb.wasm
$ od -A d -t x1 -N 8 target/wasm32-wasip2/release/platodb.wasm
$ od -A d -t x1 -N 8 target/wasm32-unknown-unknown/release/platodb.wasm
$ shasum -a 256 target/wasm32-wasip2/release/platodb.wasm
```

The wasm build's exit status for an unknown argument, 1 where the native build's is 2 (section 2.6):

```
$ wasmtime run target/wasm32-wasip2/release/platodb.wasm --version
$ wasmtime run target/wasm32-wasip2/release/platodb.wasm --frobnicate; echo "exit status $?"
```

The measuring VM's life (section 2.7), from `code/lab` on your machine: create it with a Local SSD
(`ch02-create-db1.txt`), install Rust, wasmtime, PostgreSQL 19 and SQLite 3.54.1 (`ch02-setup-db1.txt`), copy
the code, log in:

```
$ ./ssd-vm.sh db1
$ ./setup-vm.sh db1
$ ./push.sh db1 platodb ch02-lab
$ ./on.sh db1
```

On the VM, in `~/code/ch02-lab`: the versions, the disks and the fdatasync check (`ch02-vm-check-db1.txt`), the
five tests and the run (`ch02-build-db1.txt`, `ch02-run-db1.txt`), and, only on a VM whose SSD holds nothing you
want, the ext4 lazy-initialisation check of the side note in section 2.8 (`ch02-lazyinit-db1.txt`; it ERASES
`/mnt/ssd`):

```
$ ./vm-check.sh
$ ./build.sh
$ ./run.sh
$ ./lazyinit.sh
```

Delete the VM and check that nothing is left (`ch02-down-db1.txt`), from `code/lab`:

```
$ ./down.sh db1
$ gcloud compute instances list
$ gcloud compute disks list
```

## Results

`results/raw/ch02-*-mac.txt` (the author's Mac), `ch02-*-db1.txt` (n2-standard-2); the Linux verification run is
`results/verify/ch02-dbv1.txt`.
