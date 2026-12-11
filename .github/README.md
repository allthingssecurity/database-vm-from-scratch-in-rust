# A Database Virtual Machine from Scratch in Rust: the code

This is the code for the book **[A Database Virtual Machine from Scratch in Rust](https://leanpub.com/databasevmfromscratchinrust)**.
The book builds `platodb`, a small embeddable database designed like the JVM: every data model (relational SQL,
key-value, documents, graphs, columns) compiles to one bytecode that runs on one virtual machine over one ordered
key-value store and one file format. The same database file works in a command-line shell, as a library, as a
server that speaks the Postgres protocol, and in the browser (WebAssembly with OPFS storage), on Linux and macOS.

**First edition:** all 25 chapters are out. Each chapter's code is a git tag `chNN` (`ch02` to `ch25`), built
and tested on macOS and on a fresh Linux VM; the logs are in `results/raw/` and `results/verify/`. Windows is not
tested yet. The draft of the platodb Virtual Machine Specification (the book's Appendix A) is in
`spec/platodb-vm-spec.md`; the finished appendices come as a free update to the book.

Every program here ran for real; `results/raw/` holds the outputs the book quotes.

## Getting started

What you need, and where the book explains it:

- **A terminal and git**, to fetch this code and move between the chapter tags.
- **A C linker and build tools**, which Rust needs: the Xcode Command Line Tools on macOS (`xcode-select
  --install`), `build-essential` on Ubuntu or Debian.
- **Rust through rustup** (https://rustup.rs). `code/platodb/rust-toolchain.toml` pins 1.100.1 and the two
  WebAssembly targets, and rustup installs them the first time you build there. **wasmtime** 51.0.0 runs the
  WebAssembly build; `run.sh` skips that step when it is missing.
- **`sqlite3`** for chapter 1 (macOS already has it).
- **Optional:** the `gcloud` command line and a Google Cloud project with billing, only to rerun the measuring
  chapters on a VM with a local NVMe SSD.

The book's "Before you start" section and chapter 2 walk through all of this from zero. Then:

```
git clone https://github.com/allthingssecurity/database-vm-from-scratch-in-rust
cd database-vm-from-scratch-in-rust
git checkout ch02
cd code/ch02-lab
./build.sh && ./run.sh        # on Windows: .\build.ps1; .\run.ps1
```

Chapter 2 of the book walks through the lab, including the optional Google Cloud VMs for the measuring chapters.

## License

The code in this repository is under the MIT License (see `LICENSE`). The book's text is not part of this
repository and is not covered by it.
