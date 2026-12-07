-- Chapter 14's statements in PostgreSQL 19: the plans its cost-based
-- planner picks for the same queries, what an index costs a write (and
-- HOT updates, which skip it), a sort that spills ("external merge"), and
-- the constraint errors. Load the users app's users first, with bigint
-- for its INTEGER (code/ch14-indexes/README.md):
--   sed 's/INTEGER/bigint/g' users.sql | psql -X -q
--   psql -X -a -f pg.sql
-- EXPLAIN runs with ANALYZE and BUFFERS (pages: "shared hit" from
-- memory, "read" from the file) and without costs and timings, so the
-- output is counts.
\set VERBOSITY verbose
SELECT version();
DROP TABLE IF EXISTS posts, accounts;
DROP INDEX IF EXISTS users_city, users_city_name;
VACUUM ANALYZE users;
-- the Pune query without an index, then with one
EXPLAIN (ANALYZE, BUFFERS, COSTS OFF, TIMING OFF, SUMMARY OFF)
  SELECT name FROM users WHERE city = 'Pune';
CREATE INDEX users_city ON users (city);
ANALYZE users;
EXPLAIN (ANALYZE, BUFFERS, COSTS OFF, TIMING OFF, SUMMARY OFF)
  SELECT name FROM users WHERE city = 'Pune';
-- the plan platodb's fixed rule makes, by forbidding the others
SET enable_seqscan = off;
SET enable_bitmapscan = off;
EXPLAIN (ANALYZE, BUFFERS, COSTS OFF, TIMING OFF, SUMMARY OFF)
  SELECT name FROM users WHERE city = 'Pune';
RESET enable_seqscan;
RESET enable_bitmapscan;
EXPLAIN (COSTS ON) SELECT name FROM users WHERE city = 'Pune';
-- a covering index (an index-only scan needs the visibility map: VACUUM)
CREATE INDEX users_city_name ON users (city, name);
VACUUM ANALYZE users;
EXPLAIN (ANALYZE, BUFFERS, COSTS OFF, TIMING OFF, SUMMARY OFF)
  SELECT name FROM users WHERE city = 'Pune';
-- 2,000 posts, and the posts of author 42
\i posts.sql
VACUUM ANALYZE posts;
EXPLAIN (ANALYZE, BUFFERS, COSTS OFF, TIMING OFF, SUMMARY OFF)
  SELECT id, title FROM posts WHERE author = 42;
CREATE INDEX posts_author ON posts (author);
ANALYZE posts;
EXPLAIN (ANALYZE, BUFFERS, COSTS OFF, TIMING OFF, SUMMARY OFF)
  SELECT id, title FROM posts WHERE author = 42;
-- what each index costs a write; an update of a column no index holds
-- is HOT (heap-only tuple) and touches no index
CREATE INDEX posts_likes ON posts (likes);
INSERT INTO posts VALUES (2002, 42, 'and another', 0);
SELECT pg_stat_force_next_flush();
SELECT n_tup_upd, n_tup_hot_upd FROM pg_stat_user_tables
  WHERE relname = 'posts';
UPDATE posts SET title = 'edited' WHERE id = 2002;
SELECT pg_stat_force_next_flush();
SELECT n_tup_upd, n_tup_hot_upd FROM pg_stat_user_tables
  WHERE relname = 'posts';
UPDATE posts SET likes = likes + 1 WHERE id = 2002;
SELECT pg_stat_force_next_flush();
SELECT n_tup_upd, n_tup_hot_upd FROM pg_stat_user_tables
  WHERE relname = 'posts';
DELETE FROM posts WHERE id > 2000;
-- ORDER BY and LIMIT, in work_mem (4MB), then with 64kB
EXPLAIN (ANALYZE, COSTS OFF, TIMING OFF, SUMMARY OFF)
  SELECT name, city FROM users ORDER BY city DESC, name LIMIT 4;
SHOW work_mem;
EXPLAIN (ANALYZE, COSTS OFF, TIMING OFF, SUMMARY OFF)
  SELECT title FROM posts ORDER BY title;
SET work_mem = '64kB';
EXPLAIN (ANALYZE, COSTS OFF, TIMING OFF, SUMMARY OFF)
  SELECT title FROM posts ORDER BY title;
RESET work_mem;
-- GROUP BY and aggregates
EXPLAIN (COSTS OFF)
  SELECT city, count(*), min(name), max(name) FROM users
  GROUP BY city ORDER BY 2 DESC, city LIMIT 5;
SELECT city, count(*), min(name), max(name) FROM users
  GROUP BY city ORDER BY 2 DESC, city LIMIT 5;
SELECT author, count(*), sum(likes), avg(likes) FROM posts
  WHERE author = 42 GROUP BY author;
-- constraints
\i constraints.sql
-- NULLs that do clash: PostgreSQL 15's NULLS NOT DISTINCT
CREATE UNIQUE INDEX accounts_email_nnd ON accounts (email) NULLS NOT DISTINCT;
