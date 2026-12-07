# Chapter 11: The verifier

The chapter adds a verifier to platodb (`platodb-vm/src/verify.rs`, spec chapter 10): before any program runs, it
checks the types of every instruction, follows the transaction, the cursors and the NULLs in key registers along
every path by abstract interpretation, and accepts a backward jump only if it steps a cursor (`next`, `prev`) or
counts down (`loop`, the new instruction 0x06). Programs whose loops all count get a bound on their steps; every
other run is metered by fuel (PLATODB_FUEL, 100,000,000 by default). Verified runs skip the checks the verifier
proved. Programs can be stored in the database file and called by name; they are verified when stored and again
every time they are loaded (`platodb-vm/src/stored.rs`).

New commands: `platodb verify PROGRAM...`, `platodb store FILE PROGRAM...`, `platodb call FILE NAME [ARG...]`,
`platodb programs FILE`, and `platodb debug plant FILE NAME PROGRAM` (stores a program without verifying it, as
anyone who can write the file could). `PLATODB_VERIFY=off` runs a program with chapter 9's run-time checks
instead of the verifier, for experiments; `PLATODB_TRACE=stats` prints the instructions and checks of a run.

Files here: `run.sh`/`run.ps1` (the chapter's story), `build.sh`/`build.ps1` (all tests), and the programs:

- `peek.pasm`: reads a cursor it never opened, on a path only debug output takes;
- `sneak.pasm`: opens a write cursor inside a read transaction;
- `spin.pasm`: waits for a key by seeking it again and again, forever;
- `grow.pasm`: renumbers orders and meets them again (the Halloween problem), forever;
- `count.pasm`: three sessions from a token on, a counted loop with a bound;
- `orders.pasm`: puts ten orders with a counted loop;
- `del.pasm`: reads the value under a cursor whose key it deleted (chapter 10's platodb panicked here).

**Machine:** your own, any OS. No timings: every number printed is a count.

## Run it

```
$ ./build.sh        # all tests (Windows: .\build.ps1)
$ ./run.sh          # the story, native and wasm32-wasip2 (Windows: .\run.ps1)
```

By hand, from `code/platodb` after `cargo build --release` (`P=target/release/platodb`, `H=../ch11-verifier`):

```
$ $P verify $H/*.pasm ../ch09-bytecode/*.pasm
$ $P init s.db && $P debug load s.db 10000
$ PLATODB_VERIFY=off $P run s.db $H/peek.pasm "'QaZ_4Y7kvR2OljSc6BiXEs'" true
$ PLATODB_VERIFY=off PLATODB_FUEL=1000000 $P run s.db $H/spin.pasm "'nobody'"
$ $P init o.db && $P run o.db $H/orders.pasm && PLATODB_FUEL=100000 $P run o.db $H/grow.pasm
$ PLATODB_TRACE=stats $P run s.db ../ch09-bytecode/scan.pasm "'Q'" "'R'" ts:1796256000000000
$ $P store s.db $H/count.pasm && $P call s.db count "'Q'"
$ $P debug plant s.db peek $H/peek.pasm && $P call s.db peek "'QaZ_4Y7kvR2OljSc6BiXEs'" true
$ target/release/platodb-conformance --verdicts v.txt ../ch09-bytecode/{insert,rotate,scan}.pasm
```

`--verdicts OUT FILE.pasm...` damages the programs 10,000 times (chapter 9's damaged programs, checksum fixed),
makes 10,000 random programs, gives each that loads to the verifier, and runs it on a database of 20 keys: a
rejected one without the verifier, to see what it would have done, a verified one both ways, which must agree in
rows, changes, error and steps (and the steps must be within the bound). Every verdict and run goes to OUT, which
the wasm32-wasip2 build must write byte for byte the same. `--random N` changes the number of random programs.

PowerShell: `$env:PLATODB_VERIFY = 'off'` before a run, `Remove-Item Env:PLATODB_VERIFY` after; the same for
PLATODB_FUEL and PLATODB_TRACE.

## What you should see

`peek`, `sneak` and `spin` rejected before they run (24000, 25006, 42P13); without the verifier, `peek` fails only
when asked for debug output, `sneak` only at the first expired session, and `spin` runs until its fuel is gone.
`grow` verified (its loop steps a cursor) and stopped by fuel at 100,000 instructions, with the ten orders
unchanged. The conformance suite: 14 files, 118 cases, all pass, transcript of 287 lines with CRC32C `bc98a1c1`.
The verdicts: 177 of the 10,000 damaged programs load, 43 rejected, 134 verified; 57 of the 10,000 random programs
verified; every verified one runs the same both ways; 10,463 lines with CRC32C `98196a21`, native and wasm.

<!-- LINUX-VERIFY: time a scan of 10,000 sessions verified and with PLATODB_VERIFY=off (checks skipped vs made). -->

## Results

`results/raw/ch11-*-mac.txt` (the author's Mac): `ch11-run-mac.txt` (run.sh), `ch11-build-mac.txt` (fmt, clippy,
tests), `ch11-threat-ch10-mac.txt` (the hostile programs on chapter 10's platodb, which has no verifier and no fuel).
