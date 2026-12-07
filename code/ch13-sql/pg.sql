-- Chapter 13's statements and errors in PostgreSQL 19, for the wording,
-- the SQLSTATEs and the carets platodb's messages are compared with.
-- Run as: psql -X -a -f pg.sql (code/ch13-sql/README.md). bigint stands
-- for platodb's int (64 bits); PostgreSQL's int is 32. The unterminated
-- string and comment are run with psql -c: in a file, psql's own lexer
-- keeps reading the next lines into the open string.
\set VERBOSITY verbose
SELECT version();
DROP TABLE IF EXISTS users, t;
CREATE TABLE users (id bigint PRIMARY KEY, name text, city text,
  joined timestamp);
INSERT INTO users VALUES (1, 'Ada', 'Pune', '2026-01-05 10:00:00'),
  (2, 'Grace', 'Lisbon', '2026-02-11 08:30:00'),
  (3, 'Alan', 'Pune', '2026-03-02 19:45:00'), (4, 'Edsger', 'Austin', NULL),
  (5, 'Barbara', NULL, '2026-03-20 07:00:00');
-- syntax errors
SELECT name FORM users;
SELECT name FROM users WHERE;
SELECT name FROM users WHERE 1 < 2 < 3;
SELECT name, FROM users;
SELEC name FROM users;
SELECT name FROM users WHERE id = 1 junk;
SELECT "" FROM users;
SELECT x'4g';
SELECT *;
-- names
SELECT nmae FROM users;
SELECT name FROM "user";
SELECT x.name FROM users;
SELECT users.name FROM users u;
SELECT u.nmae FROM users u;
-- types
SELECT name FROM users WHERE city = 1;
SELECT name FROM users WHERE id;
SELECT name FROM users WHERE id = 1 AND city;
SELECT name + 1 FROM users;
SELECT -name FROM users;
SELECT strlen(name) FROM users;
SELECT joined::bool FROM users;
SELECT 'x'::bigint;
PREPARE p1 AS SELECT $1;
PREPARE p3 AS SELECT $1 IS NULL;
PREPARE p2 AS SELECT name FROM users WHERE id = $1 AND name = $1;
SELECT 9223372036854775807 + 1;
SELECT 1 / 0;
-- CREATE TABLE and INSERT
CREATE TABLE users (id bigint PRIMARY KEY);
CREATE TABLE t (a bigint PRIMARY KEY, b text PRIMARY KEY);
CREATE TABLE t (a bigint PRIMARY KEY, a text);
CREATE TABLE t (a bigint, PRIMARY KEY (b));
CREATE TABLE t (a bigint, PRIMARY KEY (a, a));
CREATE TABLE t (a moneybag PRIMARY KEY);
CREATE TABLE select (a bigint PRIMARY KEY);
INSERT INTO users VALUES (7, 'Kay', 'Pune', NULL), (1, 'Twice', 'Pune', NULL);
INSERT INTO users VALUES (8, 'Liskov', 'Boston', '2026-01-01', 'extra');
INSERT INTO users (id, name) VALUES (8);
INSERT INTO users (id, nmae) VALUES (8, 'x');
INSERT INTO users (id, id) VALUES (8, 9);
INSERT INTO users VALUES ('eight', 'x', 'y', NULL);
INSERT INTO users VALUES (8, 'x', 'y', 42);
INSERT INTO users VALUES (8, 'x', 'y', '2026-02-30');
INSERT INTO users VALUES (8, 'x', 'y', 'soon');
INSERT INTO nobody VALUES (1);
INSERT INTO users VALUES (7, 'Short');
INSERT INTO users VALUES (8, 'a'), (9);
SELECT * FROM users WHERE id = 7;
-- result column names
SELECT 1 + 2 * 3, (1 + 2) * 3, 7 / 2, 7.0 / 2, -2 * -3;
SELECT length(name), id::text, CAST('2.5' AS float), timestamp '2026-12-02'
  FROM users WHERE id = 2;
SELECT 'a' = 'a', NULL = NULL, NULL IS NULL, true AND NULL, false AND NULL;
SELECT NULL, 'x';
-- plans: the scan with a filter, and the lookup by primary key
ANALYZE users;
EXPLAIN (VERBOSE, COSTS OFF) SELECT name FROM users WHERE city = 'Pune';
EXPLAIN (VERBOSE, COSTS OFF) SELECT name FROM users WHERE id = 7;
SET enable_seqscan = off;
EXPLAIN (VERBOSE, COSTS OFF) SELECT name FROM users WHERE id = 7;
DROP TABLE users;
