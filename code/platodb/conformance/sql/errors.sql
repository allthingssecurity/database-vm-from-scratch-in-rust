-- Errors in statements: the SQLSTATE, PostgreSQL's message, and a caret
-- under the token the error is about (psql's form).
CREATE TABLE users (id int PRIMARY KEY, name text, city text, joined timestamp);
SELECT name FORM users;
SELECT name FROM users WHERE;
SELECT name FROM users WHERE city = 'Pune;
SELECT name FROM users WHERE 1 < 2 < 3;
SELECT name, FROM users;
SELEC name FROM users;
SELECT name FROM users WHERE id = 1 junk;
SELECT nmae FROM users;
SELECT name FROM user;
SELECT x.name FROM users;
SELECT users.name FROM users u;
SELECT u.nmae FROM users u;
SELECT name FROM users WHERE city = 1;
SELECT name FROM users WHERE id;
SELECT name FROM users WHERE id = 1 AND city;
SELECT name + 1 FROM users;
SELECT -name FROM users;
SELECT strlen(name) FROM users;
SELECT joined::bool FROM users;
SELECT 'x'::int;
SELECT $1 IS NULL;
SELECT name FROM users WHERE id = $1 AND name = $1;
SELECT *;
SELECT 1 /* never closed;
SELECT "" FROM users;
SELECT x'4g';
