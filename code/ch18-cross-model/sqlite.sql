-- Chapter 18: the same in SQLite, on the rows the social example wrote
-- (social-sqlite.sql): tables, JSON in a BLOB column (jsonb), the walk
-- as a recursive CTE, the sessions as a table WITHOUT ROWID. run.sh
-- feeds this file to the sqlite3 shell with DB set to the database.
.headers off
.print -- the signature query: a recursive CTE for the two hops
EXPLAIN QUERY PLAN
WITH RECURSIVE walk(v, d) AS (
  SELECT 4242, 0
  UNION ALL
  SELECT f.dst, walk.d + 1 FROM walk JOIN follows f ON f.src = walk.v
  WHERE walk.d < 2)
SELECT u.id, u.name, p.doc ->> '$.bio' AS bio, max(po.at) AS last_post
FROM users me, walk, users u, posts po, profiles p
WHERE me.id = 4242 AND walk.d = 2 AND u.id = walk.v
  AND u.city = me.city AND u.id <> me.id
  AND po.author = u.id AND po.at >= '2026-12-07 00:00:00' AND p.id = u.id
GROUP BY u.id, u.name, bio ORDER BY last_post DESC;
.stats vmstep
WITH RECURSIVE walk(v, d) AS (
  SELECT 4242, 0
  UNION ALL
  SELECT f.dst, walk.d + 1 FROM walk JOIN follows f ON f.src = walk.v
  WHERE walk.d < 2)
SELECT u.id, u.name, p.doc ->> '$.bio' AS bio, max(po.at) AS last_post
FROM users me, walk, users u, posts po, profiles p
WHERE me.id = 4242 AND walk.d = 2 AND u.id = walk.v
  AND u.city = me.city AND u.id <> me.id
  AND po.author = u.id AND po.at >= '2026-12-07 00:00:00' AND p.id = u.id
GROUP BY u.id, u.name, bio ORDER BY last_post DESC;
.stats off
.print -- one sign-up, one transaction
BEGIN;
INSERT INTO users VALUES (100001, 'Nova', 'Lisbon', '2026-12-07 00:00:00');
INSERT INTO follows VALUES (100001, 4242, '2026-12-07 09:00:00');
INSERT INTO profiles VALUES (100001,
  jsonb('{"handle": "nova", "bio": "Rower who likes jazz"}'));
INSERT INTO sessions VALUES ('Nv7xQ2mK9pLwR4tYc8bZ1a', 100001,
  '2026-12-21 00:00:00');
COMMIT;
SELECT count(*) FROM users;
SELECT count(*) FROM follows;
SELECT count(*) FROM profiles;
SELECT count(*) FROM sessions;
.print -- a sign-up whose third statement fails, then COMMIT
BEGIN;
INSERT INTO users VALUES (100002, 'Orin', 'Lisbon', '2026-12-07 00:00:00');
INSERT INTO follows VALUES (100002, 4242, '2026-12-07 09:05:00');
INSERT INTO profiles VALUES (100001,
  jsonb('{"handle": "orin", "bio": "Baker who likes go"}'));
INSERT INTO sessions VALUES ('Or3kT8vN2qWx5ZmP7cJh4s', 100002,
  '2026-12-21 00:00:00');
COMMIT;
SELECT count(*) FROM users;
SELECT count(*) FROM follows;
SELECT count(*) FROM profiles;
SELECT count(*) FROM sessions;
SELECT id, name FROM users WHERE id = 100002;
SELECT count(*) FROM profiles WHERE id = 100002;
.print -- one snapshot needs BEGIN: a read, another connection's commit, a read
BEGIN;
SELECT name FROM users WHERE id = 23740;
.shell "$SQLITE3" "$DB" "UPDATE users SET name = 'Sue' WHERE id = 23740"
SELECT name FROM users WHERE id = 23740;
COMMIT;
.print -- two round trips without BEGIN
SELECT name FROM users WHERE id = 23740;
.shell "$SQLITE3" "$DB" "UPDATE users SET name = 'Suis' WHERE id = 23740"
SELECT name FROM users WHERE id = 23740;
