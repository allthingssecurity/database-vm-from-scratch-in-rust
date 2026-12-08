# War stories, chapter 24

## A covering index that lost the sign of zero

What happened: `--random-sql 20000 3`, the generator's first version (no GROUP BY yet), printed one TLP
disagreement: the whole query gave a row's float as `0.0`, the part `WHERE NOT p` gave the same row as `-0.0`.

Evidence: the reducer's script: a rowid table `t0 (id, c1 float, c2 int, c3 bool)` with the row `(1, -0.0, -4,
TRUE)`, an index `t0_i1 (c2, c1)`, a table `t1` with a composite key, and `SELECT t0.c1 FROM t0 JOIN t1 ON t0.c2 =
t1.c2` giving `0.0`, the same with `WHERE t0.c3` giving `-0.0`. Shown again with the fix taken out, at seed 5 of the
finished generator (results/raw/ch24-found-mac.txt), and by proptest, shrunk to one row `(-1, -0.0, NULL)`
(results/raw/ch24-proptest-shrink-mac.txt).

Cause: without the extra condition the planner read `t0` through `t0_i1`, which holds every column the query reads
(covering), and took `c1` from the key. Spec 3.2.3 encodes -0.0 as 0.0 in a key, so that equal values have equal
keys; a row keeps the sign (2.1.4). With the condition, the plan read the row.

Fix: `covers()` in `platodb-sql/src/query.rs` refuses a float column that is not part of the table's primary key;
spec 13.4.2 says so; `conformance/sql/found.sql` keeps the case. Lesson: an encoding that forgets something is safe
only where nothing reads it back as the value.

## GROUP BY 2 grouped by the number 2

What happened: the first `versus 2000 24` found 50 differences against SQLite, all with `GROUP BY` and a constant:
`SELECT (-4), count(...) FROM t0 GROUP BY (-4)` gave `-4|10` on platodb and "1st GROUP BY term out of range" on
SQLite.

Evidence: results/raw/ch24-found-mac.txt. PostgreSQL 19 answered 42P10 for a position out of range, 42803 for a
position that names an aggregate, 42601 for a non-integer constant.

Cause: chapter 13 made `ORDER BY 2` a position, as SQL does, and chapter 14's `GROUP BY` bound its terms as plain
expressions: a constant groups every row together.

Fix: an integer constant in `GROUP BY` is a select-list position (`platodb-sql/src/query.rs`), with PostgreSQL's
three errors and 0A000 after `SELECT *`; spec 13.4.2 and seven cases in `found.sql`. Lesson: the random SQL
generator wrote `GROUP BY (-4)` because nobody would; that is its use.

## An UPDATE that changed nothing and said so

What happened: `versus 20000 1` with PostgreSQL found 15 differences in database 250, all after one statement:
`UPDATE t0 SET c2 = ('abc' || c2) WHERE ('A' < c2)` printed `0 rows, 0 changes, 50 instructions, 3 pairs sorted`
on platodb and changed three rows on SQLite and PostgreSQL.

Evidence: results/raw/ch24-found-mac.txt; the table had `PRIMARY KEY (c1, id)` and `CREATE INDEX t0_i0 ON t0 (c2)`.
TLP never saw it: every later query read the same unchanged table both ways.

Cause: the `UPDATE` changes the indexed column, so chapter 14's two-phase update collects the keys first (the
Halloween problem). It scanned the covering index `t0_i0`, and `row_key` in `platodb-sql/src/write.rs` built each
key from the key columns' registers without loading them from the entry: three keys of NULLs, no row found, no
change, no error.

Fix: `row_key` loads the key columns from the index entry first. After it: `0 rows, 9 changes, 116 instructions, 3
pairs sorted` (three rows, each with an index entry deleted and one inserted), and seeds 1, 4 and 5 at 20,000
queries compare equal on all three databases. Lesson: a self-checking oracle cannot see a wrong write that every
read agrees on; it takes a second database.

## A checkpoint that copied a misread page over the only good one

What happened: the simulation (`--sim 200 1`) ended round 162 with `platodb check: page 1: checksum mismatch
(stored 0x13118ce2, computed 0x4ec90982)` after recovery: a corrupt database file, from a run whose only fault was
one read that returned wrong bytes.

Evidence: the round replayed alone (`--sim 1 1 162`) with the same message; results/raw/ch24-found-mac.txt shows it
again (round 80 of the finished simulation) with the fix taken out.

Cause: `backfill` in `platodb-store/src/wal.rs` (chapter 6's checkpoint) read each page's newest frame from the WAL
and wrote it into the database file without checking it, then synced the file and started the WAL over. A page
read into the buffer pool is checked (chapter 4); the checkpoint's path predates the idea of a disk that lies.

Fix: the checkpoint checks each page (its CRC32C, or the header's checks for page 0) and stops with XX001 before
writing anything; spec 4.9 says so. Reading the same file for the same mistake found `rechain`, which recomputes
the checksum chain of frames a transaction overwrote from what it reads back: it now checks the page first, and
keeps the chain to be redone if the check fails. Lesson: every place that copies bytes from one file to another is
a place where a wrong read becomes a durable wrong write.

## Errors of the disk with no SQLSTATE, and the first error lost

What happened: the simulation's tally for a failed read was `none (injected read failure) 57` and `XX000 22`: no
SQLSTATE, or XX000, the code platodb's server (chapter 22) gives a bug. For lying reads it was "an earlier write or
sync failed", although no write had failed.

Evidence: results/raw/ch24-found-mac.txt, the run with both fixes taken out.

Cause: `StoreError::sqlstate` in `platodb-store/src/error.rs` had codes for a failed sync (58030) and for busy and
snapshot errors, but not for a failed read or write (`Io`), a broken pager, or a page that failed its checks
(`Format`, `Corrupt`). And the catalog check of chapter 22 (`check_catalog` in `platodb/src/lib.rs`) began the
statement's transaction, ignored any error, and let the program's own `begin` run on a pager the first error had
already marked broken.

Fix: 58030 for `Io` and `Broken`, XX001 for `Format` (but a file from a newer platodb, which is not damaged),
`NoSuchPage` and `Corrupt`, 54000 for `ValueTooLong` (spec A.1); `check_catalog` returns any error but busy
(55P03), snapshot (40001) and a read-only file (25006), which the program's `begin` reports as before. The first
version of this fix also returned 25006 from `check_catalog`, and chapter 21's run.sh, rerun, printed `error 25006:
file is read-only ...` without the instruction that spec 4.13 promises; and a file from a newer platodb said `error
XX001` at three doors and not at the fourth. Both are back as chapter 21 shows them. Lesson: the first error is the one worth reporting; later ones describe the damage, not the cause.

## A run length that wrapped around

What happened: the `format` fuzz target, 169 seconds and 5,689,637 inputs into its 30-minute run on the lab VM,
saved an input of 105 bytes that panicked with "capacity overflow".

Evidence: replayed on the Mac by `tests/fuzzed.rs`: the backtrace ends in `platodb_format::chunk::decode`; the
input is kept as `fuzz/regress/format/run-length-overflow`.

Cause: a run-length column chunk (chapter 19) lists runs and their lengths. The decoder checked `codes.len() + l >
n` before repeating a value `l` times; for a length near 2^64 (a ten-byte varint of `0xff` bytes) the sum wrapped
around to a small number, passed, and `repeat_n` asked for more memory than exists.

Fix: `l > n - codes.len()`, which cannot wrap since `codes.len() <= n`. Lesson: a bounds check written as a sum is
a bounds check that overflows; chapter 3's `never_panic` test made random chunks, but never a length that large.

## The fuzzer that could not get past the checksums

What happened: the `file` target's first five-minute run reached 497 branches and kept 17 inputs, against several
thousand branches for the others.

Cause: every page carries a CRC32C (chapter 3) and every WAL frame a chained one (chapter 6); almost every mutation
failed the first check, so the fuzzer never reached recovery or the B+tree checks. The first fix sealed every page
with `page::seal`, which writes the checksum at byte 0, but page 0 keeps its checksum at byte 60 behind the header
fields (spec 4.2), so every input with a header still failed at once.

Fix: the target seals page 0 at byte 60 and every other page at byte 0, and recomputes each frame's page checksum
and the frame chain. Lesson: a fuzzer explores what its harness lets through; measure what it reaches before
believing what it did not find.

## Lives whose fault never came

What happened: the first simulation runs armed each fault at one of the next 200 reads, 150 writes or 25 syncs. The
tally line `lives whose fault never came: 575` (of 600) said most lives ended without meeting their fault.

Cause: most reads hit the buffer pool, not the disk, and a life ends after 30 transactions; the armed operation
number was never reached. A lying read that zeroed the second half of a page also changed nothing on pages whose
second half was zeros already.

Fix: faults armed within the next 40 reads or writes and 10 syncs, a lie that inverts bits instead of zeroing them,
and a read fault armed inside recovery one time in two. The same seed now reports 132 lives whose fault never came.
Lesson: count the cases a test did not exercise; "0 broken promises" over 575 empty lives promised little.

## SELECT ALL read as a column named "all"

What happened: the first run of all 622 sqllogictest files counted 703,966 failing records as `42703 column "all"
does not exist` or `42883 function all(int) does not exist`, and 422,347 more as syntax errors in groups whose
first query began `SELECT ALL`.

Evidence: results/raw/ch24-slt-db24s.txt, run 1; by hand, `SELECT ALL col0 FROM tab0` asked for a column `all`
with the alias `col0`, and `SELECT ALL 60 * 74 FROM tab2` stopped at `60`.

Cause: `ALL` is SQL's set quantifier, the default (keep duplicates), written out in most of sqllogictest's random
queries. platodb had never met it and did not reserve the word, so it was a name.

Fix: `all` is reserved (`platodb-sql/src/ast.rs`), and the parser skips it after `SELECT` and after the parenthesis
of a call (`parser.rs`); spec 14.7, two cases in `found.sql`. Run 2 gave the right answer for 940,236 more
queries (4,098,715 of 5,728,944). Lesson: a large foreign test suite ranks missing features by how often real
queries use them; the cheapest one here was two lines.

## The sqllogictest reader that stopped at halt

What happened: five files of the evidence part stopped with an error for a record `--slt` did not know: `halt`.

Cause: chapter 14's `--slt` knew `halt` only when it applied to platodb (`["halt"] if !skip => break`); a `halt`
behind `onlyif mssql` fell through to the error for unknown records. The three files of chapter 14 have none.

Fix: a skipped `halt` is ignored (`platodb-conformance/src/slt.rs`). Lesson: a test harness has bugs of its own,
and the first large run is where they show.

## The interpreter that got slower by checking what the verifier had proved

What happened: verifying chapter 23 on Linux, the interpreter ran about 15% slower an instruction than chapter
22's, with the same instruction counts. No test failed; only a measurement could see it.

Evidence: research/perf-ch23-interp.md, measured on an n2-standard-2 lab VM: chapter 19's plan of Q1 on the rows
took a median of 4,178.963 ms on tag ch22, 4,821.007 ms on tag ch23 and 3,950.927 ms with the fix (42,037,958
instructions each); sum.pasm interpreted 121.233, 176.576 and 119.078 ms (4,000,005 instructions). `perf record`
put 14.05% of Q1's time in `temp_misuse` on ch23, 9.69% on ch22, none with the fix.

Cause: `Machine::step` began every instruction by calling `temp_misuse`, which looks up the instruction's operand
kinds with a linear search of the opcode table, and only then asked `rule()` whether the program was unverified.
For a verified program `rule()` is false and the search was wasted. Chapter 23's group-table check added a second
search, so every instruction paid for two.

Fix: `self.checked &&` in front of the call (`platodb-vm/src/interp.rs`): the condition is the old one when the
program is unverified, and false without the search when it is verified, so no result, SQLSTATE or check count
changes. On the Mac, counts only (results/raw/ch24-interp-fix-mac.txt): the suite gives the same transcript
interpreted and compiled, the 10,000 random programs of chapter 23 run the same both ways, sum.pasm still runs
4,000,005 instructions. The JIT's break-even point moves with a faster interpreter; the report estimates about
57,000 instructions, unmeasured, so the default of 40,000 stays until it is measured. Lesson: a check that only
matters for unverified programs belongs behind the question "is this program verified?", asked first.
