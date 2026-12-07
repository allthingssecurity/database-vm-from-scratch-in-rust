# A Database Virtual Machine from Scratch in Rust: the code

This is the code for the book **[A Database Virtual Machine from Scratch in Rust](https://leanpub.com/databasevmfromscratchinrust)**.
The book builds `platodb`, a small embeddable database designed like the JVM: every data model (relational SQL,
key-value, documents, graphs, columns) compiles to one bytecode that runs on one virtual machine over one ordered
key-value store and one file format. The same database file works in a command-line shell, as a library, as a
server that speaks the Postgres protocol, and in the browser (WebAssembly with OPFS storage), on Linux, macOS and
Windows.

**Early access:** chapters 1 to 15 of 25 are out (Parts I to IV: the lab, the transactional key-value store,
the virtual machine with its verifier, and key-value and SQL with indexes, sorting, joins and a planner); the rest
land here as they are written. Each chapter's code is a git tag `chNN` (`ch02` to `ch15` so far), built and tested
on macOS and on a fresh Linux VM; the logs are in `results/raw/` and `results/verify/`. Windows comes in a later
pass (`.github/workflows/ci.yml` holds the cross-OS workflow).

Every program here ran for real; `results/raw/` holds the outputs the book quotes.

## Getting started

Install Rust with rustup (https://rustup.rs), then:

```
git clone https://github.com/allthingssecurity/database-vm-from-scratch-in-rust
cd database-vm-from-scratch-in-rust
git checkout ch02
cd code/ch02-lab
./build.sh && ./run.sh        # on Windows: .\build.ps1; .\run.ps1
```

Chapter 2 of the book walks through the lab, including the optional Google Cloud VMs for the measuring chapters.
