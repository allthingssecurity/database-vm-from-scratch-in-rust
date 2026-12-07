-- Chapter 15: joins. platodb has inner joins: FROM a, b WHERE ..., and
-- JOIN ... ON, whose condition joins WHERE's. The planner chooses the
-- order of the tables and, for each, a nested loop or a hash join.
CREATE TABLE users (id int PRIMARY KEY, name text NOT NULL, city text);
INSERT INTO users VALUES (1, 'Ada', 'Pune'), (2, 'Grace', 'Lisbon'), (3, 'Alan', 'Pune'), (4, 'Edsger', 'Austin'), (5, 'Barbara', NULL);
CREATE TABLE posts (id int PRIMARY KEY, author int, title text);
INSERT INTO posts VALUES (10, 1, 'Notes'), (11, 1, 'Engines'), (12, 3, 'Machines'), (13, 4, 'GOTO'), (14, NULL, 'Anonymous'), (15, 9, 'Ghost');
CREATE TABLE follows (src int, dst int, PRIMARY KEY (src, dst));
INSERT INTO follows VALUES (2, 1), (3, 1), (4, 1), (5, 1), (1, 3), (2, 3);
SELECT u.name, p.title FROM users u JOIN posts p ON p.author = u.id ORDER BY p.id;
SELECT u.name, p.title FROM users AS u, posts AS p WHERE p.author = u.id AND u.city = 'Pune' ORDER BY 2;
EXPLAIN QUERY PLAN SELECT u.name, p.title FROM users u JOIN posts p ON p.author = u.id;
-- No index on posts.author: the posts go into a hash table once.
EXPLAIN SELECT u.name, p.title FROM users u JOIN posts p ON p.author = u.id;
-- With one, each user's posts are a seek away.
CREATE INDEX posts_author ON posts (author);
EXPLAIN QUERY PLAN SELECT u.name, p.title FROM users u JOIN posts p ON p.author = u.id;
SELECT u.name, p.title FROM users u JOIN posts p ON p.author = u.id ORDER BY p.id;
-- Three tables: who follows the authors of posts.
SELECT f.src, u.name, p.title FROM follows f JOIN users u ON u.id = f.dst JOIN posts p ON p.author = u.id ORDER BY 1, 3;
EXPLAIN QUERY PLAN SELECT f.src, u.name, p.title FROM follows f JOIN users u ON u.id = f.dst JOIN posts p ON p.author = u.id;
EXPLAIN ANALYZE SELECT f.src, u.name, p.title FROM follows f JOIN users u ON u.id = f.dst JOIN posts p ON p.author = u.id;
-- A table twice, under two names; a cross join; aggregates over a join.
SELECT a.name, b.name FROM follows f, users a, users b WHERE a.id = f.src AND b.id = f.dst AND b.city = 'Pune' ORDER BY 1, 2;
SELECT count(*) FROM users CROSS JOIN follows;
SELECT u.name, count(*) FROM users u JOIN follows f ON f.dst = u.id GROUP BY u.name ORDER BY 2 DESC;
SELECT * FROM users u JOIN follows f ON f.src = u.id WHERE f.dst = 3;
-- NULL joins nothing: post 14 has no author, post 15 an author who is not there.
SELECT count(*) FROM posts p, users u WHERE p.author = u.id;
-- Names: a column in two tables must be qualified.
SELECT id FROM users u JOIN posts p ON p.author = u.id;
SELECT x.id FROM users u;
SELECT users.id FROM users u;
SELECT 1 FROM users u, posts u;
SELECT 1 FROM users u JOIN posts p ON count(*) > 1;
SELECT 1 FROM users u JOIN posts p ON p.title;
-- What platodb does not have.
SELECT 1 FROM users u LEFT JOIN posts p ON p.author = u.id;
SELECT 1 FROM users u JOIN posts p USING (id);
SELECT 1 FROM users u NATURAL JOIN posts p;
