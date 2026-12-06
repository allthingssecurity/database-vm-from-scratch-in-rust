# Chapter 9: A bytecode for data, and its assembly language

The chapter adds the crate `platodb-vm`: the program container (`.pbc`: constants, typed registers, cursors, code,
a CRC32C), 38 instructions, platodb assembly (`.pasm`) with an assembler and a disassembler that round-trip byte
for byte, and the interpreter. The CLI gains `platodb asm`, `platodb disasm` and `platodb run`
(`PLATODB_TRACE=vm` prints every instruction executed).

Programs here: `scan.pasm` (a range of sessions with a filter), `insert.pasm` (a new session), `rotate.pasm` (a
transaction: delete one key, insert another, both or neither), `add.pasm` and `add.wat` (c = a + b on a register
machine and on WebAssembly's stack machine). `scan.sql` is the same scan for SQLite.

**Machine:** your own, any OS. No timings: every number printed is a count.

## Run it

```
$ ./build.sh                       # all tests (Windows: .\build.ps1)
$ ./run.sh                         # the chapter's story (Windows: .\run.ps1)
$ SQLITE3=/path/to/sqlite3 ./run.sh   # plus the same scan in SQLite (3.54.1 built as in chapter 3)
$ ./stack.sh                       # needs wabt (wat2wasm, wasm-objdump)
```

With wasmtime installed (chapter 2), `run.sh` also runs the VM's tests as wasm32-wasip2 under wasmtime and checks
that they print the same counts, then tells the same story with the wasm32-wasip2 build and checks that its output,
the trace included, equals the native output byte for byte, and that the assembler wrote the same `scan.pbc`.

By hand, after `./build.sh` (from `code/platodb`, with `P=target/debug/platodb`):

```
$ $P init social.db && $P debug load social.db 10000
$ $P asm ../ch09-bytecode/scan.pasm scan.pbc
$ $P run social.db scan.pbc "'Qa'" "'Qb'" ts:1796428800000000
$ PLATODB_TRACE=vm $P run social.db scan.pbc "'Qa'" "'Qb'" ts:1796428800000000
$ $P disasm scan.pbc > again.pasm && $P asm again.pasm again.pbc && cmp scan.pbc again.pbc
$ $P debug dump scan.pbc 0 100
```

PowerShell: `$env:PLATODB_TRACE = 'vm'` before the run, `Remove-Item Env:PLATODB_TRACE` after; arguments with
quotes as above (`"'Qa'"`).

## What you should see

`run.sh`: 29 hand-written programs and 2,000 random ones round-trip; of 10,000 damaged program files, all fail the
checksum, and with the checksum fixed 9,833 are rejected and 167 load (they are well-formed, not sensible: chapter
11); 25 conformance programs print what `platodb/conformance/vm/*.expected` says; the scan finds 1 session in 44
instructions and 7 in 1,374; a second insert of a token fails with 23505; a rotation onto a taken token is rolled
back; the disassembly reassembles to the same 100 bytes.

## Results

`results/raw/ch09-*-mac.txt` (the author's Mac).
