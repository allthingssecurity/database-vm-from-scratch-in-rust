-- The same table in SQLite 3.54.1, after users.sql (written by the users
-- app) has loaded the same 1,000 users: the programs of the chapter's two
-- queries and of a CREATE TABLE, the lookup's steps, and the chapter's
-- errors as SQLite words
-- them (SQLite accepts some of them). An INTEGER PRIMARY KEY is the
-- rowid, so the lookup is SeekRowid.
EXPLAIN SELECT name FROM users WHERE city = 'Pune';
EXPLAIN SELECT name, city FROM users WHERE id = 42;
EXPLAIN CREATE TABLE posts (id INTEGER PRIMARY KEY, author INT, body TEXT);
.stats vmstep
SELECT name, city FROM users WHERE id = 42;
SELECT name, city FROM users WHERE id = 1001;
.stats off
SELECT name FORM users;
SELECT name FROM users WHERE;
SELECT count(*) FROM users WHERE 1 < 2 < 3;
SELECT nmae FROM users;
SELECT name FROM user;
SELECT users.name FROM users u;
SELECT count(*) FROM users WHERE city = 1;
SELECT name + 1 FROM users WHERE id = 1;
CREATE TABLE users (id INTEGER PRIMARY KEY);
INSERT INTO users VALUES (1, 'Twice', 'Pune', 0);
INSERT INTO users VALUES (8, 'Liskov', 'Boston', 0, 'extra');
