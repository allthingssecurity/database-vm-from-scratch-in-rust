# War stories, chapter 23

## 808 of 2,000 random programs refused

What happened: the first run of the random-program test (`platodb-jit/tests/diff.rs`) passed, but its tally said
`programs: 2000, rejected: 808, same: 1192`. Four programs in ten never reached the JIT at all.

Evidence: the verifier's message for the rejected ones was 42P13, "the loop from instruction 36 back to 14 can be
entered at in ...": the generator's programs had a counted loop that the verifier (chapter 11) could reach by two
ways in.

Cause: the generator wrote a plain `jump` forward as one of its instructions. Whatever followed the `jump` up to
its target was dead code, and a later `loop` whose body started in that dead stretch was then entered both at its
head and through the jump's target. The verifier is right to refuse that (spec 10.6: a loop has one way in).

Fix: the generator writes `jump_if_null` on a random register instead of `jump`, so the code after it stays
reachable and loops keep one entry. Since then: `rejected by the verifier: 0` for seed 23 at 500 and at 10,000
programs. Lesson: a differential test that throws away 40% of its inputs still passes; read its tally, not only
its result.

## A group table that took rows after it had been read

What happened: writing spec 8.2.11 for `group`, the sentence for a sorter's 55000 ("a sorter takes no pairs once it
has been read") had no counterpart for group tables. The code had none either: `group` after `first` made a new
group and the walk with `next` went on over a table that had changed under it.

Evidence: a new case in `conformance/vm/group.pasm`, `group_after_first`, ran with no error before the fix.

Cause: the group table was written from the sorter's reading side (`first`, `next`, `key`), and its writing side
from the hash table of chapter 15, which has no "read" state.

Fix: a `read` flag in `platodb-vm/src/group.rs`, set by `first`; `group` then fails with 55000, "a group table takes
no rows once it has been read". The case now expects that error, natively, under wasmtime and in both browsers.
Lesson: writing the spec sentence by sentence next to an existing one finds the rule the code forgot.

## The command line that had lost its JIT

What happened: after `cargo test --release --workspace`, the lineitem runs printed counts lines with no
`of them compiled` part, as if the JIT were off, although `PLATODB_JIT` was unset (the default, `on`).

Evidence: rebuilding with `cargo build --release -p platodb-cli --features jit`, with no change to any source,
brought the compiled counts back.

Cause: the workspace test build rebuilt `target/release/platodb` without the cargo feature `jit`, which is off by
default, over the binary built with it a moment before. Nothing failed; the same path simply held a different
program.

Fix: `--version` of a build with the JIT now says so (`platodb 0.1.0 (JIT: wasmtime with Cranelift)`), and `run.sh`
prints it first, so the output says which program ran. Lesson: when a feature changes what a binary does, make the binary say which build
it is.
