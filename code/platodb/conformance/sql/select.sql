-- SELECT on one table: the items, WHERE, and the result columns' names
-- and types.
CREATE TABLE users (id int PRIMARY KEY, name text, city text, joined timestamp);
INSERT INTO users VALUES (1, 'Ada', 'Pune', '2026-01-05 10:00:00'), (2, 'Grace', 'Lisbon', '2026-02-11 08:30:00'), (3, 'Alan', 'Pune', '2026-03-02 19:45:00'), (4, 'Edsger', 'Austin', NULL), (5, 'Barbara', NULL, '2026-03-20 07:00:00');
SELECT name FROM users WHERE city = 'Pune';
SELECT * FROM users WHERE id = 3;
SELECT name FROM users WHERE id = 7;
SELECT u.name, u.city AS town FROM users u WHERE u.id > 3;
SELECT name FROM users WHERE city <> 'Pune';
SELECT name FROM users WHERE city IS NULL OR joined IS NULL;
SELECT name, city IS DISTINCT FROM 'Pune' AS elsewhere FROM users;
SELECT name FROM users WHERE joined >= '2026-02-01' AND NOT city = 'Lisbon';
SELECT id * 10 + 1, id / 2, id % 2, -id, id + 0.5 FROM users WHERE id <= 2;
SELECT length(name), name FROM users WHERE id = 2 AND name = 'Grace';
SELECT name FROM users WHERE id = 1 + 1;
SELECT name FROM users WHERE 2 = id;
SELECT name FROM users WHERE id = NULL;
SELECT CAST(id AS float), id::text, joined::int FROM users WHERE id = 1;
-- No FROM: one row, no transaction.
SELECT 1 + 2 * 3, (1 + 2) * 3, 7 / 2, 7.0 / 2, -2 * -3;
SELECT 'a' = 'a', NULL = NULL, NULL IS NULL, true AND NULL, false AND NULL;
SELECT '42'::int + 1, CAST('2.5' AS float), timestamp '2026-12-02 00:00:00';
SELECT NULL, $1;
SELECT -9223372036854775808, 9223372036854775807 + 1;
SELECT 1 / 0;
