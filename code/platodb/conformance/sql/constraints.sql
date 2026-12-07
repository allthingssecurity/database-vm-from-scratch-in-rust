-- Chapter 14: NOT NULL, the primary key (never NULL), and UNIQUE
-- indexes, where NULLs never clash (PostgreSQL's default).
CREATE TABLE users (id int PRIMARY KEY, email text, name text NOT NULL);
EXPLAIN CREATE TABLE t (a int NOT NULL, b text NOT NULL PRIMARY KEY);
INSERT INTO users VALUES (1, 'ada@example.org', 'Ada');
INSERT INTO users VALUES (NULL, 'x@example.org', 'X');
INSERT INTO users VALUES (2, 'x@example.org', NULL);
INSERT INTO users (id, email) VALUES (2, 'x@example.org');
INSERT INTO users VALUES ($1, $2, $3);
EXPLAIN INSERT INTO users VALUES ($1, $2, $3);
CREATE UNIQUE INDEX users_email ON users (email);
INSERT INTO users VALUES (2, 'ada@example.org', 'Twin');
INSERT INTO users VALUES (2, NULL, 'Nobody'), (3, NULL, 'Nemo');
SELECT id, name FROM users WHERE email IS NULL;
UPDATE users SET email = 'ada@example.org' WHERE id = 2;
UPDATE users SET email = 'grace@example.org' WHERE id = 2;
UPDATE users SET name = NULL WHERE id = 3;
SELECT * FROM users;
-- A unique index over rows that are not unique is refused whole.
CREATE TABLE cities (id int PRIMARY KEY, name text);
INSERT INTO cities VALUES (1, 'Pune'), (2, 'Lisbon'), (3, 'Pune');
CREATE UNIQUE INDEX cities_name ON cities (name);
SELECT * FROM cities_name;
-- Per row, as PostgreSQL checks a non-deferrable key: moving every key
-- up by one meets the next row's key.
UPDATE cities SET id = id + 1;
UPDATE cities SET id = id + 10;
SELECT * FROM cities;
