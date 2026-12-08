-- Chapter 19: the layout policy on users (layout auto), one session.
-- Scans of the whole table build its column copy; writes drop it.
SELECT city, count(*) FROM users GROUP BY city ORDER BY city;
SELECT count(*) FROM users WHERE joined >= TIMESTAMP '2026-10-01 00:00:00';
SELECT city, count(*) FROM users GROUP BY city ORDER BY city;
SELECT count(*) FROM users WHERE joined >= TIMESTAMP '2026-10-01 00:00:00';
UPDATE users SET city = 'Cork' WHERE id = 1;
UPDATE users SET city = 'Cork' WHERE id = 2;
UPDATE users SET city = 'Cork' WHERE id = 3;
UPDATE users SET city = 'Cork' WHERE id = 4;
UPDATE users SET city = 'Cork' WHERE id = 5;
UPDATE users SET city = 'Cork' WHERE id = 6;
UPDATE users SET city = 'Cork' WHERE id = 7;
UPDATE users SET city = 'Cork' WHERE id = 8;
UPDATE users SET city = 'Cork' WHERE id = 9;
SELECT count(*) FROM users WHERE joined >= TIMESTAMP '2026-10-01 00:00:00';
