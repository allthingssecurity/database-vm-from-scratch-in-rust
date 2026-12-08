-- Chapter 17 in PostgreSQL 19: the follows example's users and follows
-- (users-pg.tsv, follows-pg.tsv, in the folder psql runs in), and the
-- chapter's questions as joins and recursive CTEs. First: does this
-- PostgreSQL know SQL/PGQ's GRAPH_TABLE? Its keywords say, and so does
-- trying. Counts, not timings: EXPLAIN (ANALYZE, BUFFERS) with TIMING
-- OFF prints rows and buffer hits.
\pset pager off
SELECT version();
SELECT word, catdesc FROM pg_get_keywords()
  WHERE word IN ('graph', 'graph_table', 'property', 'vertex', 'edge');
CREATE TABLE users (id int PRIMARY KEY, name text, city text,
  joined timestamp);
CREATE TABLE follows (src int, dst int, since timestamp,
  PRIMARY KEY (src, dst));
\copy users FROM 'users-pg.tsv'
\copy follows FROM 'follows-pg.tsv'
CREATE INDEX follows_dst ON follows (dst);
VACUUM ANALYZE users;
VACUUM ANALYZE follows;
SELECT count(*) FROM users;
SELECT count(*) FROM follows;
SELECT pg_relation_size('follows') / 8192 AS heap_pages,
  pg_relation_size('follows_pkey') / 8192 AS pkey_pages,
  pg_relation_size('follows_dst') / 8192 AS dst_pages;
-- SQL/PGQ, if this build has it.
CREATE PROPERTY GRAPH social VERTEX TABLES (users)
  EDGE TABLES (follows SOURCE KEY (src) REFERENCES users (id)
    DESTINATION KEY (dst) REFERENCES users (id));
SELECT * FROM GRAPH_TABLE (social
  MATCH (a IS users WHERE a.id = 4242)-[e IS follows]->(b IS users)
  COLUMNS (b.id, b.name));
-- One hop: a join.
SELECT u.id, u.name, u.city, f.since FROM follows f
  JOIN users u ON u.id = f.dst WHERE f.src = 4242 ORDER BY u.id;
EXPLAIN (ANALYZE, BUFFERS, COSTS OFF, TIMING OFF, SUMMARY OFF)
SELECT u.id, u.name, u.city, f.since FROM follows f
  JOIN users u ON u.id = f.dst WHERE f.src = 4242;
-- A celebrity's followers.
SELECT count(*) FROM follows WHERE dst = 7;
-- Friends of friends: walks, and distinct users.
SELECT count(*) FROM follows f1, follows f2
  WHERE f1.src = 4242 AND f2.src = f1.dst;
SELECT count(DISTINCT f2.dst) FROM follows f1, follows f2
  WHERE f1.src = 4242 AND f2.src = f1.dst;
-- Walks of one to three hops, and of one to six: recursive CTEs.
WITH RECURSIVE w(v, d) AS (SELECT 4242, 0 UNION ALL
  SELECT f.dst, w.d + 1 FROM w JOIN follows f ON f.src = w.v
  WHERE w.d < 3)
SELECT count(*), count(DISTINCT v) FROM w WHERE d >= 1;
EXPLAIN (ANALYZE, BUFFERS, COSTS OFF, TIMING OFF, SUMMARY OFF)
WITH RECURSIVE w(v, d) AS (SELECT 4242, 0 UNION ALL
  SELECT f.dst, w.d + 1 FROM w JOIN follows f ON f.src = w.v
  WHERE w.d < 3)
SELECT count(*) FROM w WHERE d >= 1;
WITH RECURSIVE w(v, d) AS (SELECT 4242, 0 UNION ALL
  SELECT f.dst, w.d + 1 FROM w JOIN follows f ON f.src = w.v
  WHERE w.d < 6)
SELECT count(*) FROM w WHERE d >= 1;
-- PostgreSQL 14's CYCLE clause marks a walk that comes back to a user
-- it has seen, and stops it there: paths, not walks.
WITH RECURSIVE w(v, d) AS (SELECT 4242, 0 UNION ALL
  SELECT f.dst, w.d + 1 FROM w JOIN follows f ON f.src = w.v
  WHERE w.d < 6) CYCLE v SET looped USING path
SELECT count(*) FILTER (WHERE NOT looped) AS paths,
  count(*) FILTER (WHERE looped) AS cut FROM w WHERE d >= 1;
-- No bound: UNION ALL goes on until something stops it.
SET statement_timeout = '20s';
WITH RECURSIVE w(v) AS (SELECT 4242 UNION ALL
  SELECT f.dst FROM w JOIN follows f ON f.src = w.v)
SELECT count(*) FROM (SELECT v FROM w LIMIT 1000000) x;
RESET statement_timeout;
-- UNION keeps each user once, so it ends.
WITH RECURSIVE r(v) AS (SELECT 4242 UNION
  SELECT f.dst FROM r JOIN follows f ON f.src = r.v)
SELECT count(*) FROM r;
