-- Chapter 18: a GRAPH_TABLE is planned with the tables around it. A
-- walk is one more relation of the join: driven when a column of its
-- first or last vertex is equal to a column of a table before it (it
-- then seeks that vertex by its key), or run on its own and joined to
-- what follows it. Its estimate comes from ANALYZE: the edges per
-- vertex, the vertices.
CREATE TABLE users (id int PRIMARY KEY, name text, city text);
CREATE TABLE follows (src int, dst int, PRIMARY KEY (src, dst));
CREATE TABLE posts (id int PRIMARY KEY, author int, at int, text text);
CREATE INDEX posts_author ON posts (author);
CREATE COLLECTION profiles;
INSERT INTO users VALUES (1, 'Ana', 'Pune'), (2, 'Ben', 'Cork'), (3, 'Chi', 'Pune'), (4, 'Dev', 'Pune'), (5, 'Eve', 'Tartu'), (6, 'Fay', 'Pune');
INSERT INTO follows VALUES (1, 2), (1, 3), (2, 4), (3, 4), (3, 6), (2, 5), (4, 1), (6, 1);
INSERT INTO posts VALUES (1, 4, 10, 'chess'), (2, 4, 12, 'go'), (3, 6, 3, 'old'), (4, 5, 11, 'tea'), (5, 6, 11, 'jazz');
INSERT INTO profiles VALUES (1, '{"bio": "Ana"}'), (3, '{"bio": "Chi"}'), (4, '{"bio": "Dev plays chess"}'), (5, '{}'), (6, '{"bio": "Fay"}');
CREATE GRAPH social EDGE follows FROM users TO users;
ANALYZE;
-- The signature query: one statement, one program, one snapshot. A
-- seek finds user 1, drives the walk (a seek of its first vertex), and
-- each friend of a friend drives a seek, an index search and a
-- document.
EXPLAIN QUERY PLAN SELECT u.id, u.name, JSON_VALUE(p.doc, '$.bio') AS bio, max(po.at) AS last_post FROM users me, GRAPH_TABLE (social MATCH (a)-[IS follows]->(f)-[IS follows]->(x) COLUMNS (a.id AS me, x.id AS who)) g, users u, posts po, profiles p WHERE me.id = 1 AND g.me = me.id AND u.id = g.who AND u.city = me.city AND u.id <> me.id AND po.author = u.id AND po.at >= 10 AND p.id = u.id GROUP BY u.id, u.name, JSON_VALUE(p.doc, '$.bio') ORDER BY last_post DESC;
SELECT u.id, u.name, JSON_VALUE(p.doc, '$.bio') AS bio, max(po.at) AS last_post FROM users me, GRAPH_TABLE (social MATCH (a)-[IS follows]->(f)-[IS follows]->(x) COLUMNS (a.id AS me, x.id AS who)) g, users u, posts po, profiles p WHERE me.id = 1 AND g.me = me.id AND u.id = g.who AND u.city = me.city AND u.id <> me.id AND po.author = u.id AND po.at >= 10 AND p.id = u.id GROUP BY u.id, u.name, JSON_VALUE(p.doc, '$.bio') ORDER BY last_post DESC;
-- The same rows from joins of follows, two of them for the two hops.
SELECT u.id, u.name, JSON_VALUE(p.doc, '$.bio') AS bio, max(po.at) AS last_post FROM users me, follows f1, follows f2, users u, posts po, profiles p WHERE me.id = 1 AND f1.src = me.id AND f2.src = f1.dst AND u.id = f2.dst AND u.city = me.city AND u.id <> me.id AND po.author = u.id AND po.at >= 10 AND p.id = u.id GROUP BY u.id, u.name, JSON_VALUE(p.doc, '$.bio') ORDER BY last_post DESC;
-- Driven at its last vertex: the walk seeks it and runs backwards.
EXPLAIN QUERY PLAN SELECT g.a, u.name FROM users u, GRAPH_TABLE (social MATCH (a)->(b) COLUMNS (a.id AS a, b.id AS b)) g WHERE u.id = 4 AND g.b = u.id;
SELECT g.a, u.name FROM users u, GRAPH_TABLE (social MATCH (a)->(b) COLUMNS (a.id AS a, b.id AS b)) g WHERE u.id = 4 AND g.b = u.id;
-- The column of the walk may stand on either side of the =.
EXPLAIN QUERY PLAN SELECT g.a, g.b, u.name FROM GRAPH_TABLE (social MATCH (a)->(b) COLUMNS (a.id AS a, b.id AS b)) g, users u WHERE u.id = g.b AND u.city = 'Tartu';
SELECT g.a, g.b, u.name FROM GRAPH_TABLE (social MATCH (a)->(b) COLUMNS (a.id AS a, b.id AS b)) g, users u WHERE u.id = g.b AND u.city = 'Tartu';
-- A walk with a start of its own is cheap: it goes first and drives
-- the seeks.
EXPLAIN QUERY PLAN SELECT g.a, g.b, u.name FROM GRAPH_TABLE (social MATCH (a WHERE a.id = 3)->(b) COLUMNS (a.id AS a, b.id AS b)) g, users u WHERE u.id = g.b;
SELECT g.a, g.b, u.name FROM GRAPH_TABLE (social MATCH (a WHERE a.id = 3)->(b) COLUMNS (a.id AS a, b.id AS b)) g, users u WHERE u.id = g.b;
-- A filter of the walk's own stays in the walk.
SELECT g.a, g.b, u.name FROM GRAPH_TABLE (social MATCH (a WHERE a.city = 'Pune')->(b) COLUMNS (a.id AS a, b.id AS b)) g, users u WHERE u.id = g.b AND u.city = 'Cork';
-- A quantified walk, driven by each user of a scan.
EXPLAIN QUERY PLAN SELECT me.name, g.b FROM users me, GRAPH_TABLE (social MATCH (a)->{1,2}(b) COLUMNS (a.id AS a, b.id AS b)) g WHERE me.city = 'Cork' AND g.a = me.id;
SELECT me.name, g.b FROM users me, GRAPH_TABLE (social MATCH (a)->{1,2}(b) COLUMNS (a.id AS a, b.id AS b)) g WHERE me.city = 'Cork' AND g.a = me.id ORDER BY g.b;
-- Two walks in one query: still one GRAPH_TABLE per query (chapter 17).
SELECT g.a, h.b FROM users me, GRAPH_TABLE (social MATCH (a)->(b) COLUMNS (a.id AS a, b.id AS b)) g, GRAPH_TABLE (social MATCH (a)->(b) COLUMNS (a.id AS a, b.id AS b)) h WHERE me.id = 2 AND g.a = me.id AND h.a = g.b ORDER BY h.b;
-- No row for the driving vertex: no walk.
SELECT g.a FROM users me, GRAPH_TABLE (social MATCH (a)->(b) COLUMNS (a.id AS a, b.id AS b)) g WHERE me.id = 99 AND g.a = me.id;
