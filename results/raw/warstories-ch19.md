# War stories, chapter 19

## A GROUP BY that read 98 chunks cost 306,195 page fetches

What happened: in the first run of `policy.sql`, the third scan of `users` (the one that builds the copy and then
reads it) printed `306195 page fetches`, more than the 302,329 of the same query on the rows, though its own counts
said it read 98 groups and 98 chunks.

Evidence: the scan before it, on the rows, cost 302,329; the scan after it, on the copy, 1,151. Only the scan that
triggered the build was expensive.

Cause: the policy builds the copy inside `observe`, before the statement runs, on the same pager. The build reads
every row of `users` and writes 98 groups, and those page fetches landed in the counter the statement's report
subtracts from, so the report charged the build to the query.

Fix: `observe` measures the fetches it spends (`policy_fetches`) and the shell subtracts
`Database::policy_page_fetches()` from the statement's count. The same scan now reports 1,108 page fetches. The
build's cost is real, and the notice says a build happened; it is not the query's.

## Groups the zone map had ruled out still had their chunks read

What happened: `SELECT count(*), max(at) FROM posts WHERE author >= 90000` on the copy reported 242 filters skipped
by zone maps, yet 245 chunks read and more page fetches than expected.

Evidence: 244 groups; 242 zone skips; 245 chunks, about one per group, where the selection was empty in most of
them.

Cause: `sel_ge` with a zone map that said "no row can pass" emptied the selection without reading the `author`
chunk, as designed. But the next instruction, `col_max` on `at`, read the `at` chunk of every group before looking
at the selection, and then folded nothing.

Fix: a fold with an empty selection returns its register unchanged (a count adds 0) and reads no chunk; spec 8.2.15
says so. Now 27 chunks read and 1,921 page fetches.

## ANALYZE choked on the copy: syntax error at or near COLUMNS

What happened: the conformance suite's second pass, every SQL case with a copy on every table, failed at the first
`ANALYZE` with a syntax error at or near `COLUMNS`.

Evidence: the copy's catalog definition is `COLUMNS OF t`, not a `CREATE TABLE`. `ANALYZE` without a table name
analyzes every table, and it found its tables by parsing every definition in the catalog that was not an index's.

Cause: the copy is a new kind of catalog definition, and the code that lists the tables did not know it.

Fix: `analyze` and the listing of tables skip any definition for which `columns::copy_of(def)` names a table.

## The kill loop never left the first group

What happened: the first `sqlcrash` runs with `layout=columnar` passed, but `platodb columns crash.db t` showed one
group: the table never held more than 131 rows, then 405 after a change to the mix.

Evidence: most inserts of the loop's mix failed with 23505: they drew keys from `n(400)`, the range chapter 14 used
to make collisions likely, and an `INSERT` of several rows with one duplicate key inserts none.

Cause: the loop was built to test unique keys and indexes, not growth; a copy that never splits or adds a group
tests a small part of the copy's code.

Fix: for `layout=columnar`, the loop's inserts use keys `61 * i + fresh`, new keys in a batch of 60, while the
other statements keep their mix. The table now reaches 4,462 rows in 7 groups at a kill, and `check` compares the
copy with the rows after each of the 100 kills.

## The policy test was off by one, twice

What happened: the test of the policy expected the copy to be built at the third scan after `ANALYZE` and dropped
at the eighth write; it was built at the second scan and dropped at the ninth write.

Evidence: the test inserts 5,000 rows in five statements, scans four times (no build: without statistics the
planner guesses 1,000 rows, under the 2,048 the policy asks for), runs `ANALYZE`, then scans again. The counts are
per connection and include everything before `ANALYZE`.

Cause: the five inserts count as five writes and the four scans before `ANALYZE` as scans, so the second scan after
it is the sixth, the first to outnumber the writes. After the build the counts start again; two scans allow eight
writes, and the ninth is the first that is more than four per scan. The policy was right and the test's arithmetic
was not.

Fix: the test checks the moves where the rules put them (built at the second scan, dropped at the ninth write),
with comments that do the arithmetic, and checks the sums (357500 before the updates, 357501 after) on the copy and
on the rows.

## EXPLAIN ANALYZE said "actual 244 rows" for a scan that returned 83,153

What happened: `EXPLAIN ANALYZE` of the folded sum printed `actual 244 rows` on the scan line.

Evidence: the scan's loop runs once per group, and `EXPLAIN ANALYZE` counts how often each step's loop body runs.

Cause: chapter 15's counter assumes a loop body is a row. A folded scan's body is a group.

Fix: on a line that says `aggregates folded per group`, the count is printed as `actual 244 groups`, and the last
line adds the group counts (`244 groups (488 chunks read, 0 filters skipped by zone maps, 332995 values)`).

## SQLite's float sum was not platodb's, and neither was DuckDB's

What happened: Q1's `sum_base_price` for flags A/F printed 5345870014.560011 in platodb (rows and copy alike),
5345870014.56 in SQLite 3.54.1 and 5345870014.560003 in DuckDB 2.0.1.

Evidence: five more DuckDB runs gave ...560001 once and ...560002 four times; with `SET threads = 1`, ...560011
three times (`results/raw/ch19-extras-mac.txt`). SQLite's `src/func.c` at version-3.54.1 keeps `double rErr; /*
Error term for Kahan-Babushka-Neumaier summation */`.

Cause: three orders of addition. platodb adds in key order on both plans; DuckDB adds per thread and combines the
partial sums in the order the threads finish; SQLite adds in scan order with a compensation term. Floating-point
addition is not associative.

Fix: none needed in platodb; spec 9.4 now says that `col_sum` adds in key order so that the two plans give the
same bits, and the chapter explains why the other two differ.

## The row plan's answer differed from SQLite's by one post

What happened: an early run's count of this week's posts was one higher on platodb's rows than in SQLite.

Evidence: run.sh inserts a post into `social.db` to show what its commit writes, and SQLite is loaded from the
files the social example wrote before that insert. The post was dated 2026-12-07, inside the week the question asks
about.

Fix: the inserted posts are dated 2026-12-06, before the window, and the first insert comes before the row
questions, so every system answers the same question about the same posts: 83,153.
