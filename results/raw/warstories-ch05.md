# War stories, chapter 5

## 1. A bug that a million random operations walk past

What happened: the first version of the model test (four random phases) never shrank the tree below three levels,
so I added a step that deletes 90% or all of the keys in a random order. To see what that step is worth, I removed
one line from `remove_child` in a throwaway build: when the right-most child of an interior page is freed, the last cell's child must become the page's new
link; without the line, the link keeps pointing at the freed page. Evidence: results/raw/ch05-mutation-mac.txt.
The model test without the step (random puts, deletes and seeks in four phases, a full check after each phase)
passed with 100,000 operations. With 2,000,000 it failed in its fourth phase,
after more than 750,000 operations, and not where the bug is: the freed leaf had been reused as an overflow page while the parent still
pointed at it, and a later descent stopped with "overflow page inside a B+tree". The model test as committed failed in its first round
of deletes, after 50,000 operations.
Cause: random puts and deletes at any mix rarely empty a whole leaf, and almost never the right-most child of a
page, so the code that frees pages hardly runs. A test has to drive the tree into the shapes where that code runs:
empty pages, a shrinking root, a free list that is then reused.

## 2. Deleting 90% leaves the leaves 7.3% full

What happened: after deleting 899,975 of a million random sessions, platodb's 15,299 leaves are 7.3% full and only
28 pages went to the free list; SQLite 3.54.1, given the same deletes, has 2,032 leaves at 47.3%, one level less,
and 8,813 pages on its free list (results/raw/ch05-run-mac.txt). Cause: platodb frees a page only when it is empty
(PostgreSQL nbtree's rule), and random deletes rarely empty one; SQLite rebalances a page with its siblings after
a delete. Putting 500,000 new random sessions in afterwards grew the file by nothing: random keys land in the
sparse leaves. Keys that only grow (a time, a sequence) would never come back to them.

## 3. Full separators cost a level

What happened: with suffix truncation off, the same million random sessions need a fourth level, and its root
holds one separator and two children (results/raw/ch05-run-mac.txt). Cause: a 25-byte separator makes a cell of
30 bytes, 32 with its slot, so a page holds at most 127 of them; the 15,313 leaves need 149 parents, and those need
2 more under the root. With separators of 4.5 bytes on average, 64 parents hold the leaves and one root holds the
64.
