-- Chapter 15's joins in PostgreSQL 19: the plans its planner picks, its
-- estimates beside the real row counts, before and after ANALYZE, and a
-- hash join that spills into batches. Load the users app's users first,
-- with bigint for its INTEGER (code/ch15-planner/README.md):
--   sed 's/INTEGER/bigint/g' users.sql | psql -X -q
--   psql -X -a -f pg.sql
-- EXPLAIN runs with ANALYZE and BUFFERS and without timings, so its
-- output is estimates ("rows=") and counts ("actual ... rows=").
\set VERBOSITY verbose
SELECT version();
DROP TABLE IF EXISTS posts, follows;
-- No ANALYZE behind our back: autovacuum would analyze a new table.
ALTER TABLE users SET (autovacuum_enabled = off);
CREATE TABLE posts (id int PRIMARY KEY, author int NOT NULL, title text, likes int)
  WITH (autovacuum_enabled = off);
INSERT INTO posts SELECT id, id % 100 + 1, 'post ' || id, id % 7 FROM users;
INSERT INTO posts SELECT id + 1000, id % 100 + 1, 'reply ' || id, id % 5 FROM users;
-- follows.sql, with bigint for since (users.joined is bigint here)
CREATE TABLE follows (src int, dst int, since bigint, PRIMARY KEY (src, dst))
  WITH (autovacuum_enabled = off);
INSERT INTO follows SELECT id, 1, joined FROM users WHERE id <> 1;
INSERT INTO follows SELECT id, id % 997 + 2, joined FROM users WHERE id % 997 + 2 <> id;
INSERT INTO follows SELECT id, id * 7 % 991 + 2, joined FROM users WHERE id * 7 % 991 + 2 <> id AND id * 7 % 991 <> id % 997;
SELECT relname, reltuples, relpages FROM pg_class WHERE relname IN ('users', 'posts', 'follows') ORDER BY 1;
-- the posts of the people user 42 follows: no index on posts.author
EXPLAIN (ANALYZE, BUFFERS, TIMING OFF, SUMMARY OFF)
  SELECT p.title FROM follows f JOIN posts p ON p.author = f.dst WHERE f.src = 42;
CREATE INDEX posts_author ON posts (author);
EXPLAIN (ANALYZE, BUFFERS, TIMING OFF, SUMMARY OFF)
  SELECT p.title FROM follows f JOIN posts p ON p.author = f.dst WHERE f.src = 42;
-- the celebrity: the posts of the users user 1's followers follow,
-- before ANALYZE, then after
EXPLAIN (ANALYZE, BUFFERS, TIMING OFF, SUMMARY OFF)
  SELECT f.src, p.title FROM follows f JOIN posts p ON p.author = f.dst WHERE f.dst = 1;
ANALYZE users, posts, follows;
SELECT attname, n_distinct, most_common_vals, most_common_freqs
  FROM pg_stats WHERE tablename = 'follows' AND attname = 'dst';
EXPLAIN (ANALYZE, BUFFERS, TIMING OFF, SUMMARY OFF)
  SELECT f.src, p.title FROM follows f JOIN posts p ON p.author = f.dst WHERE f.dst = 1;
-- the war story's query: user 1 named through users, not in follows
EXPLAIN (ANALYZE, BUFFERS, TIMING OFF, SUMMARY OFF)
  SELECT u.name, p.title FROM users u, follows f, posts p
  WHERE u.id = 1 AND f.dst = u.id AND p.author = f.src;
-- the Pune followers of user 1
EXPLAIN (ANALYZE, BUFFERS, TIMING OFF, SUMMARY OFF)
  SELECT u.name FROM follows f JOIN users u ON u.id = f.src
  WHERE f.dst = 1 AND u.city = 'Pune';
-- PostgreSQL turns f.dst = 1 and p.author = f.dst into p.author = 1:
-- no join condition is left, so no hash join. A join of every follow
-- to the posts of its user: a hash join, then one that does not fit in
-- work_mem (64kB, its least; hash_mem_multiplier 1, not its default 2,
-- so that a hash table gets work_mem too) and splits into batches.
EXPLAIN (ANALYZE, BUFFERS, TIMING OFF, SUMMARY OFF)
  SELECT count(*) FROM follows f JOIN posts p ON p.author = f.dst;
SET work_mem = '64kB';
SET hash_mem_multiplier = 1.0;
EXPLAIN (ANALYZE, BUFFERS, TIMING OFF, SUMMARY OFF)
  SELECT count(*) FROM follows f JOIN posts p ON p.author = f.dst;
EXPLAIN (ANALYZE, BUFFERS, TIMING OFF, SUMMARY OFF)
  SELECT f.src, p.title FROM follows f JOIN posts p ON p.author = f.dst;
RESET work_mem;
RESET hash_mem_multiplier;
