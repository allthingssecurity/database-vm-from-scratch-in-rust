-- Chapter 17: graphs. A property graph is a definition over tables:
-- its vertices are rows of a vertex table, its edges rows of an edge
-- table whose key starts with (source, destination). GRAPH_TABLE's
-- MATCH finds the paths of a pattern; `expand` (spec 9.3) gives each
-- vertex's edges, and an index on the destination gives them backwards.
CREATE TABLE users (id int PRIMARY KEY, name text, city text);
CREATE TABLE follows (src int, dst int, since int, PRIMARY KEY (src, dst));
INSERT INTO users VALUES (1, 'Ana', 'Pune'), (2, 'Ben', 'Cork'), (3, 'Chi', 'Pune'), (4, 'Dev', 'Osaka'), (5, 'Eve', 'Tartu'), (6, 'Fay', 'Cork');
INSERT INTO follows VALUES (1, 2, 2020), (1, 3, 2021), (2, 3, 2022), (3, 1, 2023), (3, 4, 2024), (4, 5, 2025), (6, 6, 2026);
-- The short form takes each end from the edge table's primary key; the
-- definition is kept in its long form, as a row of platodb_graph.
EXPLAIN CREATE GRAPH social EDGE follows FROM users TO users;
CREATE GRAPH social EDGE follows FROM users TO users;
SELECT * FROM platodb_graph;
CREATE GRAPH social EDGE follows FROM users TO users;
CREATE TABLE social (id int PRIMARY KEY);
SELECT * FROM social;
-- One hop, each way, with the edge's own column.
SELECT * FROM GRAPH_TABLE (social MATCH (a IS users WHERE a.id = 1)-[e IS follows]->(b IS users) COLUMNS (a.name AS who, e.since, b.name AS whom));
SELECT * FROM GRAPH_TABLE (social MATCH (a WHERE a.id = 3)<-[e]-(b) COLUMNS (b.name, e.since));
EXPLAIN QUERY PLAN SELECT * FROM GRAPH_TABLE (social MATCH (a WHERE a.id = 3)<-[e]-(b) COLUMNS (b.name, e.since));
EXPLAIN SELECT * FROM GRAPH_TABLE (social MATCH (a WHERE a.id = 3)<-[e]-(b) COLUMNS (b.name, e.since));
-- The walk starts at the end it can seek: here, b.
SELECT * FROM GRAPH_TABLE (social MATCH (a)-[e]->(b WHERE b.id = 3) COLUMNS (a.name, e.since)) ORDER BY 1;
EXPLAIN QUERY PLAN SELECT * FROM GRAPH_TABLE (social MATCH (a)-[e]->(b WHERE b.id = 3) COLUMNS (a.name, e.since));
-- Two hops; a variable met twice is the same vertex (a cycle).
SELECT * FROM GRAPH_TABLE (social MATCH (a WHERE a.id = 1)->(b)->(c) WHERE c.id <> a.id COLUMNS (b.id AS b, c.id AS c));
SELECT * FROM GRAPH_TABLE (social MATCH (a)->(b)->(c)->(a) COLUMNS (a.id, b.id AS b, c.id AS c));
SELECT * FROM GRAPH_TABLE (social MATCH (a)->(a) COLUMNS (a.name));
-- Quantified edges: every walk of 1 to 3 hops, each a row.
SELECT * FROM GRAPH_TABLE (social MATCH (a WHERE a.id = 1)-[IS follows]->{1,3}(b) COLUMNS (b.id, b.name));
SELECT * FROM GRAPH_TABLE (social MATCH (a WHERE a.id = 4)->{0,2}(b) COLUMNS (b.id));
SELECT * FROM GRAPH_TABLE (social MATCH (a WHERE a.id = 4)<-{2}(b) COLUMNS (b.id));
SELECT fof, count(*) FROM GRAPH_TABLE (social MATCH (a WHERE a.id = 1)->{2}(b) COLUMNS (b.id AS fof)) GROUP BY fof ORDER BY fof;
EXPLAIN QUERY PLAN SELECT * FROM GRAPH_TABLE (social MATCH (a WHERE a.id = 1)->{1,3}(b) COLUMNS (b.id));
-- Conditions outside GRAPH_TABLE on its columns, and a join.
SELECT * FROM GRAPH_TABLE (social MATCH (a)-[e]->(b) WHERE e.since >= 2024 COLUMNS (a.id AS a, b.id AS b, e.since)) g WHERE g.a < 6;
SELECT u.name, g.n FROM users u, GRAPH_TABLE (social MATCH (a)->(b) COLUMNS (a.id AS a, b.id AS n)) g WHERE g.a = u.id AND u.city = 'Pune';
EXPLAIN QUERY PLAN SELECT u.name, g.n FROM users u, GRAPH_TABLE (social MATCH (a)->(b) COLUMNS (a.id AS a, b.id AS n)) g WHERE g.a = u.id AND u.city = 'Pune';
-- What platodb refuses.
SELECT * FROM GRAPH_TABLE (social MATCH (a)-[]->*(b) COLUMNS (b.id));
SELECT * FROM GRAPH_TABLE (social MATCH (a)-[]->{2,}(b) COLUMNS (b.id));
SELECT * FROM GRAPH_TABLE (social MATCH (a)-[e]-(b) COLUMNS (b.id));
SELECT * FROM GRAPH_TABLE (social MATCH (a)-[e]->{1,2}(b) COLUMNS (b.id));
SELECT * FROM GRAPH_TABLE (social MATCH (a)-[]->{3,1}(b) COLUMNS (b.id));
SELECT * FROM GRAPH_TABLE (social MATCH (a WHERE a.id = 1), (b) COLUMNS (b.id));
SELECT * FROM GRAPH_TABLE (social MATCH (a)-[IS posts]->(b) COLUMNS (b.id));
SELECT * FROM GRAPH_TABLE (social MATCH (a)->(b) COLUMNS (b.nope));
SELECT * FROM GRAPH_TABLE (social MATCH (a)->(b) COLUMNS (a.id, b.id AS id));
SELECT * FROM GRAPH_TABLE (users MATCH (a) COLUMNS (a.id));
SELECT * FROM GRAPH_TABLE (nope MATCH (a) COLUMNS (a.id));
-- The long form, checked against the tables.
CREATE PROPERTY GRAPH g2 VERTEX TABLES (users KEY (name)) EDGE TABLES (follows SOURCE KEY (src) REFERENCES users (id) DESTINATION KEY (dst) REFERENCES users (id));
CREATE PROPERTY GRAPH g2 VERTEX TABLES (users) EDGE TABLES (follows SOURCE KEY (nope) REFERENCES users (id) DESTINATION KEY (dst) REFERENCES users (id));
CREATE PROPERTY GRAPH g2 VERTEX TABLES (users) EDGE TABLES (follows SOURCE KEY (src) REFERENCES posts (id) DESTINATION KEY (dst) REFERENCES users (id));
CREATE TABLE likes (who int, what text, PRIMARY KEY (who, what));
CREATE PROPERTY GRAPH g2 VERTEX TABLES (users) EDGE TABLES (likes SOURCE KEY (who) REFERENCES users (id) DESTINATION KEY (what) REFERENCES users (id));
CREATE GRAPH g2 EDGE users FROM users TO users;
-- An edge table keyed by its own id: both ways need an index.
CREATE TABLE posts (id int PRIMARY KEY, author int, replyto int);
INSERT INTO posts VALUES (10, 1, NULL), (11, 2, 10), (12, 3, 10), (13, 1, 12);
CREATE PROPERTY GRAPH threads VERTEX TABLES (posts) EDGE TABLES (posts SOURCE KEY (id) REFERENCES posts (id) DESTINATION KEY (replyto) REFERENCES posts (id));
DROP PROPERTY GRAPH social;
DROP PROPERTY GRAPH social;
DROP PROPERTY GRAPH users;
-- The index stays, and the next graph uses it.
CREATE PROPERTY GRAPH social VERTEX TABLES (users) EDGE TABLES (follows SOURCE KEY (src) REFERENCES users (id) DESTINATION KEY (dst) REFERENCES users (id));
SELECT count(*) FROM GRAPH_TABLE (social MATCH (a)<-(b) COLUMNS (a.id));
SELECT * FROM GRAPH_TABLE (threads MATCH (p WHERE p.id = 13)-[IS posts]->{1,3}(q) COLUMNS (q.id, q.author));
SELECT * FROM GRAPH_TABLE (threads MATCH (p WHERE p.id = 10)<-[r IS posts]-(q) COLUMNS (q.id, q.author));
EXPLAIN QUERY PLAN SELECT * FROM GRAPH_TABLE (threads MATCH (p WHERE p.id = 10)<-[r IS posts]-(q) COLUMNS (q.id, q.author));
SELECT * FROM GRAPH_TABLE (threads MATCH (p)-[IS posts]->(q) COLUMNS (p.id, q.id AS q)) ORDER BY 1;
