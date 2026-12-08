# War stories, chapter 21

## Two copies of the library that differed by their own name

What happened: `repro.sh` built the C library in a second folder with `--remap-path-prefix` for the source and for
Cargo's home, and compared it with the one built here. The binary and `libplatodb.a` came out the same bytes;
`libplatodb.dylib` did not. Rebuilt the same way for the record, the two dylibs differ in 144 bytes (`cmp -l`).

Evidence: results/raw/ch21-repro-mac.txt (the `target/noname` experiment): `otool -l` on the two files differs in the
`LC_ID_DYLIB` load command's `name`, which is the absolute path of the build folder
(`.../target/noname/release/build/platodb/<hash>/out/libplatodb.dylib`), and in the `LC_UUID`, which the linker
computes from the contents.

Cause: a Mach-O shared library records its own install name, the path a program linked against it will look for at
run time, and the linker's default is the path it wrote the file to. `--remap-path-prefix` rewrites the paths the
compiler emits; the install name comes from the linker, so the flag never sees it.

Fix: `package.sh` and `repro.sh` link the library with `-C link-arg=-Wl,-install_name,@rpath/libplatodb.dylib`,
which is also what a released library should carry (a program finds it along its own run-time search path, not in
a folder on the build machine). With it, all three files are the same bytes from both folders. Lesson: path
remapping covers what the compiler writes, not what the linker writes; compare the files with `otool -l` (or
`readelf -a` on Linux) when only one artifact differs.

## Every error said "error" twice

What happened: the first `query.c` printed the `error CODE:` prefix twice in front of every failed statement's
message, and Python's `query.py` did the same. (The output of that first version was not kept.)

Cause: `pdb_errmsg` returns platodb's `Error` as `Display` prints it, which already starts with `error CODE:`, and the
programs added their own `error %s:` prefix with `pdb_sqlstate`.

Fix: the C and Python programs print `pdb_errmsg` alone; the SQLSTATE stays available separately
(`pdb_sqlstate`, `platodb.Error.sqlstate`) for programs that branch on it. Lesson: decide once which side of an ABI
formats a message, and write it in the header (`pdb_errmsg`'s doc says what it holds).

## A read-only file whose error had no code

What happened: the shell's write to `readonly.db` (write version 2) failed with a message and no SQLSTATE, and C's
`pdb_sqlstate` returned an empty string, while every other failure in the chapter carried a code.

Cause: the store's `StoreError::ReadOnly`, added in chapter 3 for this rule and never reached by a test before, had
no entry in `sqlstate()`.

Fix: it maps to PostgreSQL's 25006 (`read_only_sql_transaction`), the code a write in a read-only transaction gets;
spec 4.13 and A.1 say so. Lesson: a rule with no test that reaches it has never had its error path looked at;
`platodb debug version` exists so the version rules can be reached.

## cbindgen and the whole crate

What happened: run on the whole `platodb` crate, cbindgen 0.29.4 warned about every `#[cfg(feature = "capi")]` (it
wants a `[defines]` entry to translate each cfg into a C `#if`), and the header included chapter 19's planner
constants (`POLICY_*`), which are public Rust `const`s but not part of the C ABI.

Fix: cbindgen runs on the single file `src/capi.rs` (`cbindgen --config cbindgen.toml --output include/platodb.h
src/capi.rs`), with `parse_deps = false`. The header holds exactly what `capi.rs` exports.

## A stale header that only cbindgen noticed

What happened: the first recorded `build.sh` on the Mac failed at its last step: `include/platodb.h differs from
cbindgen's output`, missing the doc lines of four `pdb_bind_*` functions added to `capi.rs` after the header was
last written.

Evidence: the first try of results/raw/ch21-build-mac.txt (not kept; the kept file is the run after the fix).

Fix: regenerate the header; `build.sh` keeps the comparison, so a change to `capi.rs` without a new header fails
the build wherever cbindgen is installed. Lesson: a generated file in the repository needs a check that it is still
what the generator writes.

## trim-paths is not there yet

What happened: Cargo's profile setting `trim-paths = "all"`, the tidy way to keep build paths out of binaries,
stopped the build: "feature `trim-paths` is required ... not stabilized in this version of Cargo (1.100.1
(3acc79c0c 2026-11-05))".

Evidence: results/raw/ch21-repro-mac.txt (last command). The fix is the compiler flag `--remap-path-prefix`, passed
in RUSTFLAGS by `package.sh` and `repro.sh`.
