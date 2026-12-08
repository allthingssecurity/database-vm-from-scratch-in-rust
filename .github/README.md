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

Install Rust with rustup (https://rustup.rs), then:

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
