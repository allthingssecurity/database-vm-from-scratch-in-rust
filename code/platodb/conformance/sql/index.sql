-- Chapter 14: a secondary index, its entries, and the queries that use
-- it. CREATE INDEX fills the index from the rows already there.
CREATE TABLE users (id int PRIMARY KEY, name text NOT NULL, city text, joined timestamp);
INSERT INTO users VALUES (1, 'Ada', 'Pune', '2026-01-05 10:00:00'), (2, 'Grace', 'Lisbon', '2026-02-11 08:30:00'), (3, 'Alan', 'Pune', '2026-03-02 19:45:00'), (4, 'Edsger', 'Austin', NULL), (5, 'Barbara', NULL, '2026-03-20 07:00:00');
CREATE INDEX users_city ON users (city);
EXPLAIN CREATE INDEX users_joined ON users (joined DESC);
EXPLAIN SELECT name FROM users WHERE city = 'Pune';
SELECT name FROM users WHERE city = 'Pune';
SELECT name FROM users WHERE city = 'Paris';
SELECT name FROM users WHERE city = NULL;
SELECT id FROM users WHERE city = 'Pune' AND name = 'Alan';
-- A covering index: every column the query reads is in the index.
CREATE INDEX users_city_name ON users (city, name);
EXPLAIN SELECT name FROM users WHERE city = 'Pune';
SELECT name FROM users WHERE city = 'Pune';
-- Each write keeps every index in step: one change per index.
EXPLAIN INSERT INTO users VALUES (6, 'Kay', 'Pune', NULL);
INSERT INTO users VALUES (6, 'Kay', 'Pune', NULL);
SELECT id, name FROM users WHERE city = 'Pune';
-- A descending index, and a key prefix of a composite primary key.
CREATE INDEX users_joined ON users (joined DESC);
SELECT name FROM users WHERE joined = '2026-03-02 19:45:00';
CREATE TABLE follows (follower int, followee int, since timestamp, PRIMARY KEY (follower, followee));
INSERT INTO follows VALUES (1, 2, NULL), (1, 3, NULL), (2, 1, NULL), (3, 1, NULL);
EXPLAIN SELECT followee FROM follows WHERE follower = 1;
SELECT followee FROM follows WHERE follower = 1;
-- Names: an index is not a table, and two relations share no name.
SELECT * FROM users_city;
CREATE INDEX users_city ON users (name);
CREATE INDEX users_x ON users (nmae);
CREATE INDEX users_y ON nobody (name);
DROP INDEX users_city_name;
DROP INDEX users;
DROP TABLE users_city;
DROP TABLE follows;
SELECT * FROM follows;
