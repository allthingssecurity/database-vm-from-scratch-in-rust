-- Chapter 18 in PostgreSQL 19: the social example's rows (users.tsv,
-- follows.tsv, posts.tsv, profiles.tsv, sessions.tsv, in the folder
-- psql runs in), as tables, jsonb and a recursive CTE in one database.
-- The signature query; one sign-up as one transaction, and one that
-- fails at its third statement; then what a snapshot is under READ
-- COMMITTED and under REPEATABLE READ, with a second session's commit
-- in between (\! runs psql, a second connection, inside the first
-- one's transaction). Run with psql -X -a -d g -f pg.sql. Counts, not
-- timings: EXPLAIN (ANALYZE, BUFFERS) with TIMING OFF.
\pset pager off
SELECT version();
CREATE TABLE users (id int PRIMARY KEY, name text, city text,
  joined timestamp);
CREATE TABLE follows (src int, dst int, since timestamp,
  PRIMARY KEY (src, dst));
CREATE TABLE posts (id int PRIMARY KEY, author int NOT NULL,
  at timestamp, text text);
CREATE TABLE profiles (id int PRIMARY KEY, doc jsonb NOT NULL);
CREATE TABLE sessions (token text PRIMARY KEY, "user" int,
  expires timestamp);
\copy users FROM 'users.tsv'
\copy follows FROM 'follows.tsv'
\copy posts FROM 'posts.tsv'
\copy profiles FROM 'profiles.tsv'
\copy sessions FROM 'sessions.tsv'
CREATE INDEX posts_author ON posts (author);
CREATE INDEX follows_dst ON follows (dst);
CREATE INDEX user_sessions ON sessions ("user", token);
VACUUM ANALYZE;
SELECT (SELECT count(*) FROM users) AS users,
  (SELECT count(*) FROM follows) AS follows,
  (SELECT count(*) FROM posts) AS posts,
  (SELECT count(*) FROM profiles) AS profiles,
  (SELECT count(*) FROM sessions) AS sessions;
-- The signature query: the walk as a recursive CTE, the bio from jsonb.
WITH RECURSIVE walk(v, d) AS (
  SELECT 4242, 0
  UNION ALL
  SELECT f.dst, walk.d + 1 FROM walk JOIN follows f ON f.src = walk.v
  WHERE walk.d < 2)
SELECT u.id, u.name, p.doc ->> 'bio' AS bio, max(po.at) AS last_post
FROM users me, walk, users u, posts po, profiles p
WHERE me.id = 4242 AND walk.d = 2 AND u.id = walk.v
  AND u.city = me.city AND u.id <> me.id
  AND po.author = u.id AND po.at >= '2026-12-07 00:00:00' AND p.id = u.id
GROUP BY u.id, u.name, p.doc ->> 'bio' ORDER BY last_post DESC;
EXPLAIN (ANALYZE, BUFFERS, COSTS OFF, TIMING OFF, SUMMARY OFF)
WITH RECURSIVE walk(v, d) AS (
  SELECT 4242, 0
  UNION ALL
  SELECT f.dst, walk.d + 1 FROM walk JOIN follows f ON f.src = walk.v
  WHERE walk.d < 2)
SELECT u.id, u.name, p.doc ->> 'bio' AS bio, max(po.at) AS last_post
FROM users me, walk, users u, posts po, profiles p
WHERE me.id = 4242 AND walk.d = 2 AND u.id = walk.v
  AND u.city = me.city AND u.id <> me.id
  AND po.author = u.id AND po.at >= '2026-12-07 00:00:00' AND p.id = u.id
GROUP BY u.id, u.name, p.doc ->> 'bio' ORDER BY last_post DESC;
-- One sign-up, one transaction.
BEGIN;
INSERT INTO users VALUES (100001, 'Nova', 'Lisbon', '2026-12-07 00:00:00');
INSERT INTO follows VALUES (100001, 4242, '2026-12-07 09:00:00');
INSERT INTO profiles VALUES (100001,
  '{"handle": "nova", "bio": "Rower who likes jazz"}');
INSERT INTO sessions VALUES ('Nv7xQ2mK9pLwR4tYc8bZ1a', 100001,
  '2026-12-21 00:00:00');
COMMIT;
SELECT (SELECT count(*) FROM users) AS users,
  (SELECT count(*) FROM follows) AS follows,
  (SELECT count(*) FROM profiles) AS profiles,
  (SELECT count(*) FROM sessions) AS sessions;
-- A sign-up whose third statement fails, then COMMIT.
BEGIN;
INSERT INTO users VALUES (100002, 'Orin', 'Lisbon', '2026-12-07 00:00:00');
INSERT INTO follows VALUES (100002, 4242, '2026-12-07 09:05:00');
INSERT INTO profiles VALUES (100001,
  '{"handle": "orin", "bio": "Baker who likes go"}');
INSERT INTO sessions VALUES ('Or3kT8vN2qWx5ZmP7cJh4s', 100002,
  '2026-12-21 00:00:00');
COMMIT;
SELECT (SELECT count(*) FROM users) AS users,
  (SELECT count(*) FROM follows) AS follows,
  (SELECT count(*) FROM profiles) AS profiles,
  (SELECT count(*) FROM sessions) AS sessions;
-- READ COMMITTED, the default: each statement takes its own snapshot.
BEGIN;
SELECT name FROM users WHERE id = 23740;
\! psql -X -q -d g -c "UPDATE users SET name = 'Sue' WHERE id = 23740"
SELECT name FROM users WHERE id = 23740;
COMMIT;
-- REPEATABLE READ: the transaction's first statement takes the snapshot.
BEGIN ISOLATION LEVEL REPEATABLE READ;
SELECT name FROM users WHERE id = 23740;
\! psql -X -q -d g -c "UPDATE users SET name = 'Suis' WHERE id = 23740"
SELECT name FROM users WHERE id = 23740;
COMMIT;
SELECT name FROM users WHERE id = 23740;
