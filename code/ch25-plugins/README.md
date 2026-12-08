# Chapter 25: Languages as plugins, and what it cost

A **plugin** is a front end someone else wrote, loaded by platodb at run time as a WebAssembly module. It gets two
texts, the tables it may read and a request in its own language, and gives back one: a program in platodb
assembly. platodb then assembles, verifies, admits (only the tables the plugin was shown, only to read) and runs that
program like any other.

What changed in platodb:

- **The new crate `platodb-plugin`** (spec 13.8): `Plugin::load` compiles a module with wasmtime 51 (the JIT's
  dependency, with the same features) and refuses one that imports anything or lacks the ABI's exports;
  `Plugin::compile` runs one request in a fresh instance with 10,000,000 units of fuel, a 16 MiB memory limit and a
  512 KiB stack, and checks every address the plugin hands back; `describe` builds the catalog lines a plugin is
  shown; `admit` refuses a program that writes or reads a table the plugin was not shown (42501). Errors: 54000
  (fuel), 53200 (memory), 38000 (any other trap), 39000 (the ABI), 42601 (the plugin's own error about a request).
- **The command line** (`platodb-cli`, cargo feature `plugin`, off by default): `platodb plugin [explain] FILE
  PLUGIN.wasm REQUEST`; `PLATODB_TRACE=plugin` prints what the plugin was shown and what the request cost it.
- **`platodb/src/capi.rs`**: one `// SAFETY:` comment that chapter 25's count of `unsafe` blocks found missing.
- **Tests**: `platodb-plugin/tests/sandbox.rs` builds small modules by hand (with `wasm-encoder`, a test-only
  dependency), one for each way a plugin can go wrong.

Files here:

- `plugins/`: the plugins, a Cargo workspace of their own built for `wasm32-unknown-unknown`. `abi/` is the plugin's
  half of the ABI (the `export!` macro); `pipeline/` is the pipeline language (`users | where id = 42 | follow
  follows | select name`); `spin/`, `snoop/`, `hog/` and `liar/` misbehave on purpose (an endless loop, a read
  outside their memory, a gigabyte allocation, programs that write, read login tokens or use an unopened cursor).
- `build.sh`/`build.ps1`: every test of the workspace, the command line with plugins and the JIT, and the plugins.
- `run.sh`/`run.ps1`: the chapter's story on a social app of 10,000 users, the misbehaving plugins, `platodb check`
  afterwards, the conformance suite interpreted and compiled (and under wasmtime when it is on the PATH), and the
  workspace counted: lines, `unsafe` blocks, binary sizes. Counts only; nothing is timed.

Machine: your own, Linux, macOS or Windows, with Rust 1.100.1 and the `wasm32-unknown-unknown` target (chapter 2).

    ./build.sh && ./run.sh            # Linux, macOS
    .\build.ps1; .\run.ps1            # Windows, PowerShell

More requests to try, after `run.sh` (in `work/`):

    P=../../platodb/target/release/platodb
    $P plugin social.db pipeline.wasm "users | where city = 'Cork' | where id < 100 | select id, name"
    $P plugin explain social.db pipeline.wasm "users | where id = 7 | follow follows | follow follows"
    PLATODB_TRACE=plugin $P plugin social.db pipeline.wasm "posts | where author = 42 | select at, text"
