# War stories, chapter 18

## The signature query ran out of fuel on the chapter 17 build

What happened: the first run of the signature query on the social example's 100,000 users, with the chapter 17
binary, stopped with `error 54000: instruction 75 (next c4, L56): the run used up its fuel of 100000000
instructions` (`results/raw/ch18-extras-mac.txt`).

Evidence: its plan (same file) puts the tables first and the `GRAPH_TABLE` last: `2 nested loop, each time scan
users AS u, filter u.city = me.city ...` (est 12,500 rows), then the posts and profiles of each, then `5 graph
social: scan users AS a`, `6 expand a -[follows]-> f`, `7 expand f -[follows]-> x ..., filter g.me = me.id AND u.id
= g.who`. For every user of 4242's city with a post this week, the walk ran from every one of the 100,000 users.

Cause: chapter 17 compiled a `GRAPH_TABLE` as the innermost loop, as chapter 16 does for `JSON_TABLE`, and tested
the join's conditions on its columns only there. That was enough for a pattern on its own and for the small join in
`conformance/sql/graph.sql`, never for a walk among large tables.

Fix: the walk became a relation of the planner (spec 13.4.6), driven by a seek of its start vertex when the join
gives it one. The same query: 1,423 instructions, 83 edges expanded. One plan of chapter 17's conformance file
changed with it (two lines of `graph.expected`, rows unchanged).

## `u.id = g.b` did not drive the walk, `g.b = u.id` did

What happened: a conformance case meant to show a walk run on its own and driving a seek (`... GRAPH_TABLE (...)
g, users u WHERE u.id = g.b AND u.city = 'Tartu'`) printed `2 nested loop, each time graph social: scan users AS
a`, with `filter u.id = g.b` at the last step, while the case with `g.b = u.id` seeked the walk's end.

Evidence: `col_cmp` in `platodb-sql/src/plan.rs` turns a comparison into (column, operator, other side), taking the
left side when it is a column. Access paths come from the column's relation only, so `u.id = g.b` was a path for
`u`, never for `g`.

What we tried: taking whichever side belongs to the relation, for every relation. The conformance suite then
failed in `sql/join.sql`: chapter 15's `... posts p JOIN users u ON p.author = u.id` became `scan posts`, `seek
users`, where chapter 15's text and `join.expected` print a scan of `users` and a hash join. A better plan, but a
change to chapter 15's printed plans.

Fix: the walk takes either side (`col_cmp_of`); tables keep chapter 15's rule, so chapters 15 to 17 print what they
printed. The asymmetry for tables is left as it is and noted in `research/notes-ch18.md`.

## The linker's first output jumped to the next instruction

What happened: the first linked sign-up (`platodb txn ... explain`) had `jump L9` at 8 followed by `L9: open c1`
at 9, and the same after every part but the last: 41 instructions where 37 do the work.

Cause: each part ends with `halt`, which the linker turned into a jump to the next part's start. When the `halt` is
the part's last instruction, the next part's start is the very next instruction.

Fix: a part's last `halt` is dropped when another part follows; a `halt` elsewhere in a part still becomes a jump
(spec 13.4.7). The labels that pointed at a dropped instruction land where the next one does.

## A thousand posts in one INSERT asked the verifier for too much work

What happened: the social example's first load stopped after the follows with `Rejected { code: "54000", msg: "the
program needs more than 16777216 units of verification work" }`.

Cause: the verifier spends one unit per instruction it visits plus one per cursor and tracked register in the state
it carries (spec 10.2). `INSERT INTO posts VALUES` with 1,000 rows writes each row and its `posts_author` entry: a
long straight program whose registers all stay tracked, so the work grows with the product of the two. Users,
follows and profiles at 1,000 rows each stayed under the limit.

Fix: the example sends posts 250 to an `INSERT` (`examples/social.rs`). The limit is the verifier's defence against
programs built to make it slow, and stays.

## The paused statement that proved nothing

What happened: the snapshot example first paused the signature query itself after one row, let the other
connection commit, and printed the rest: before-the-rename rows, as hoped. But the same rows would have come out
with no snapshot at all.

Cause: the signature query ends with `GROUP BY` and `ORDER BY`, both sorters. Its first `step` runs every loop to
the end, reads every page it needs and fills the sorters; the later steps only read the sorter. The commit came
after the last read of the file.

Fix: the example pauses the query's rows before grouping (the same joins and walk, no `GROUP BY`, no `ORDER BY`), so
the walk and the seeks run between steps, after the commit: four rows read after it, all from before it. The test
`a_paused_statement_reads_one_snapshot_of_every_model` does the same with a query without a sorter.
