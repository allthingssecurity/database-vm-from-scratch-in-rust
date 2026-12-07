-- Chapter 15: ANALYZE reads every row of a table and keeps what it
-- learned in the table platodb_stat; the planner's estimates come from
-- there, or from fixed guesses before the first ANALYZE.
CREATE TABLE users (id int PRIMARY KEY, name text NOT NULL, city text);
INSERT INTO users VALUES (1, 'Ada', 'Pune'), (2, 'Grace', 'Lisbon'), (3, 'Alan', 'Pune'), (4, 'Edsger', 'Austin'), (5, 'Barbara', NULL), (6, 'Kay', 'Pune'), (7, 'Ken', 'Pune'), (8, 'Fran', 'Cork');
CREATE INDEX users_city ON users (city);
EXPLAIN QUERY PLAN SELECT name FROM users WHERE city = 'Pune';
EXPLAIN QUERY PLAN SELECT name FROM users WHERE id > 2 AND id <= 6;
EXPLAIN ANALYZE SELECT name FROM users WHERE id > 2 AND id <= 6;
EXPLAIN ANALYZE SELECT name FROM users WHERE city < 'D';
EXPLAIN ANALYZE;
ANALYZE users;
SELECT * FROM platodb_stat;
-- Pune is half the table: a scan is cheaper than an index walk that
-- reads half the rows twice.
EXPLAIN ANALYZE SELECT name FROM users WHERE city = 'Pune';
EXPLAIN ANALYZE SELECT name FROM users WHERE city = 'Cork';
EXPLAIN ANALYZE SELECT name FROM users WHERE city IS NULL;
EXPLAIN ANALYZE SELECT name FROM users WHERE id > 2 AND id <= 6;
-- New rows are not in the statistics until the next ANALYZE.
INSERT INTO users VALUES (9, 'Lin', 'Cork'), (10, 'Mo', 'Cork');
EXPLAIN ANALYZE SELECT name FROM users WHERE city = 'Cork';
ANALYZE;
SELECT tbl, col, rows, distinct_values, common_values, common_counts FROM platodb_stat WHERE col = 'city';
EXPLAIN ANALYZE SELECT name FROM users WHERE city = 'Cork';
ANALYZE nobody;
ANALYZE users_city;
-- Writes take their access from the planner too.
EXPLAIN QUERY PLAN UPDATE users SET name = 'x' WHERE id >= 9;
EXPLAIN QUERY PLAN DELETE FROM users WHERE city = 'Cork';
EXPLAIN QUERY PLAN INSERT INTO users VALUES (11, 'Ola', 'Oslo');
EXPLAIN QUERY PLAN SELECT 1 + 1;
EXPLAIN QUERY PLAN CREATE TABLE t (a int PRIMARY KEY);
