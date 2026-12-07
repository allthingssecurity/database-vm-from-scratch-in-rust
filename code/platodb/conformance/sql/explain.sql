-- EXPLAIN prints the program a statement compiles to, verified, in
-- platodb assembly, and runs nothing.
CREATE TABLE users (id int PRIMARY KEY, name text, city text, joined timestamp);
CREATE TABLE follows (follower int, followee int, since timestamp, PRIMARY KEY (follower, followee));
EXPLAIN SELECT name FROM users WHERE city = 'Pune';
EXPLAIN SELECT name FROM users WHERE id = 7;
EXPLAIN SELECT since FROM follows WHERE followee = 2 AND follower = 1;
EXPLAIN SELECT followee FROM follows WHERE follower = 1;
EXPLAIN SELECT name, length(city) FROM users WHERE joined > '2026-01-01' AND city IS NOT NULL;
EXPLAIN INSERT INTO users VALUES (1, 'Ada', 'Pune', '2026-01-05 10:00:00');
EXPLAIN INSERT INTO follows (follower, followee) VALUES (1, 2), (1, 3);
EXPLAIN SELECT 1 + 2 * 3 AS seven;
SELECT * FROM users;
