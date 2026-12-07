-- Chapter 14: ORDER BY with a sorter, LIMIT and OFFSET, GROUP BY and
-- the aggregates. NULLs sort last ascending, first descending, as in
-- PostgreSQL.
CREATE TABLE users (id int PRIMARY KEY, name text, city text, score float);
INSERT INTO users VALUES (1, 'Ada', 'Pune', 9.5), (2, 'Grace', 'Lisbon', 7.0), (3, 'Alan', 'Pune', NULL), (4, 'Edsger', 'Austin', 8.25), (5, 'Barbara', NULL, 7.0), (6, 'Kay', 'Pune', 6.5);
EXPLAIN SELECT name FROM users ORDER BY name;
SELECT name FROM users ORDER BY name;
SELECT name, score FROM users ORDER BY score DESC, name;
SELECT name, city FROM users ORDER BY city, id DESC;
SELECT name, city FROM users ORDER BY city DESC NULLS LAST, 1;
SELECT name AS who FROM users ORDER BY who LIMIT 2;
SELECT name FROM users ORDER BY id LIMIT 2 OFFSET 3;
SELECT name FROM users WHERE city = 'Pune' LIMIT 1;
SELECT name FROM users LIMIT 0;
SELECT name FROM users LIMIT $1;
SELECT name FROM users LIMIT -1;
SELECT name FROM users ORDER BY 3;
EXPLAIN SELECT city, count(*) FROM users GROUP BY city;
SELECT city, count(*), count(score), sum(score), avg(score), min(name), max(name) FROM users GROUP BY city;
SELECT city, count(*) AS n FROM users GROUP BY city HAVING count(*) > 1;
SELECT city, avg(score) FROM users GROUP BY city ORDER BY 2 DESC NULLS LAST;
SELECT count(*), sum(id), min(score), max(score) FROM users;
SELECT count(*), sum(id), avg(id) FROM users WHERE id > 100;
SELECT length(city), count(*) FROM users GROUP BY length(city) ORDER BY 1;
SELECT name, count(*) FROM users GROUP BY city;
SELECT city FROM users WHERE count(*) > 1;
SELECT sum(name) FROM users;
SELECT max(count(*)) FROM users;
SELECT sum(id) FROM users GROUP BY id % 2 ORDER BY 1;
SELECT 9223372036854775807 + 0 AS big, sum(id) FROM users;
