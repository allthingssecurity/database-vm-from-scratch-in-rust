# War stories, chapter 22

## The server that compiled SQL as assembly

What happened: the first query through `platodb serve` failed: the server had handed the SQL text to the platodb
assembly loader, not to the SQL front end, although the same text worked in `platodb sql`.

Evidence: `platodb/src/lib.rs`, `impl From<&str> for Source`: a bare string is platodb assembly (spec 7's text
form), and SQL must be wrapped as `Source::sql(...)`. The server's two `prepare` calls now both use `Source::sql`
(`platodb-server/src/session.rs`).

Cause: `db.prepare(text)` compiles because `&str` converts into `Source`, and the conversion chapter 12 chose for a
plain string is assembly. The type checker had no way to know which language the server meant.

Fix: `Source::sql(text)` in both places (a first `sed` fixed only the one-line call; the second call spans two
lines). Lesson: a convenient `From` impl picks a default meaning for every caller who forgets to say which one.

## `\d users` and the comment that vanished

What happened: `\d users` through the server failed, so psql printed an error instead of the table.

Evidence: psql 19's queries for `\d`, captured with `psql -E`, each begin with a comment such as `/* Get matching
relations to describe */` (research/notes-ch22.md). The server recognised the catalog queries by that comment,
after splitting the Query text into statements.

Cause: chapter 13's splitter returns each statement from its first token, so the leading comment was gone by the
time the catalog matcher saw the text.

Fix: `session.rs` asks `catalog::answer` about the whole Query text before splitting it. Lesson: when a protocol
peer marks its messages with comments, look at the bytes it sent, not at what your parser kept.

## psycopg's goodbye

What happened: `python/prepared.py` failed at its end: psycopg sent a statement the server answered with a syntax
error.

Evidence: the wire trace in results/raw/ch22-run-mac.txt ends with `Query "DEALLOCATE ALL"` after the script's
`ROLLBACK`, now answered `CommandComplete DEALLOCATE ALL`.

Cause: psycopg drops the statements it prepared on the server with `DEALLOCATE ALL`, a PostgreSQL statement platodb
had never needed, since its prepared statements belonged to one program's `Statement` object.

Fix: the session handles `DEALLOCATE [PREPARE] name | ALL` itself, dropping the named statements it keeps (spec
13.7). Lesson: a driver's housekeeping is part of the protocol you have to speak, even though no user typed it.

## Different rows, still a conflict

What happened: the third part of `python/isolation.py` (A writes row 1 after B committed a change to row 2) gave
`UPDATE 1` on PostgreSQL 19 at both READ COMMITTED and REPEATABLE READ, and 40001 on platodb.

Evidence: results/raw/ch22-isolation-mac.txt.

Cause: not a bug. platodb's snapshot is the whole database's WAL position (chapter 7), so any commit after A's
snapshot makes A's write stale; PostgreSQL checks the row it updates.

Fix: none in this chapter; it is documented in spec 12.3 and in the chapter's table. Row-level conflict checks are
part of the stage 2 design (facts 0b). Lesson: "snapshot isolation" names a promise about what a reader sees; how
often a writer is refused depends on the granularity of the check.

## Fifty-eight page fetches from nowhere

What happened: chapter 19's `run.sh`, run on the chapter 22 build and on the chapter 21 build the same afternoon,
printed different page counts in two places: the query that makes the layout policy build a column copy fetched
1,166 pages instead of 1,108, and the write that makes it drop the copy 183 instead of 128. Every other count was
the same.

Evidence: results/raw/ch22-earlier-mac.txt (the ch19 lines, before and after the fix, are noted in its header).

Cause: a statement now compiles again in two cases: when the connection's schema version moved (chapter 14's rule,
`refresh`), and when the catalog digest taken at prepare differs from the one read before the run (this chapter's
check for other connections). When the layout policy built or dropped a copy, `refresh` compiled the statement
again but kept the old digest, so the check saw a "changed" catalog and compiled it a second time. The checks' own
fetches are not counted; the second compile's are.

Fix: `refresh` takes a new digest when it compiles again (`platodb/src/lib.rs`). With it, chapter 19's counts are
the chapter 21 build's again. Lesson: two caches of "what was this compiled against" must move together, and an
earlier chapter's printed counts are a test of that.

## Group commit that grouped nothing

What happened: the first full `run.sh` with the sessions' WAL counts printed, for each of pgbench's three modes,
`1000 commits (0 made durable by another session's sync), 1015 syncs of the WAL`, and for 1,000 one-row inserts
from 8 clients `1001 commits (0 made durable by another session's sync), 1016 syncs of the WAL`. Group commit was
on, and the sync ran after the writer lock was released: in a smaller run of 400 inserts with `PLATODB_TRACE=txn`,
every commit printed `sync after unlock`. Yet nearly every sync covered exactly one commit (in that smaller run, one
session's 50 commits had 1 covered by another session's sync).

Evidence: those two lines, from the run made before the fix on 2026-12-07 (the run was replaced by the one in
results/raw/ch22-run-mac.txt, which prints 490, 487 and 489 shared of 1,000, and 737 of 1,001).

Cause: `group.rs` kept the frames written and the frames durable under one mutex, and held that mutex across the
sync, so that committers arriving during a sync would wait and then find their frames covered. But a committer
records its written frames under the writer lock, through the same mutex: the second committer blocked there, with
the writer lock in hand, until the first one's sync ended. Nobody else could write a commit frame during a sync, so
there was never anything for the next sync to share.

Fix: two mutexes: `GROUP` for the counts, held for a moment, and `SYNC`, held across a sync, so syncs take turns
while commits keep being written. Lesson: a count that says "0 shared" is a better test of group commit than a
timing; it needs no quiet machine and it cannot be explained away by noise.
