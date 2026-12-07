-- The social app's first rows and queries, for platodb sql FILE < social.sql
INSERT INTO users VALUES
  (1, 'Ada', 'Pune', '2026-01-05 10:00:00'),
  (2, 'Grace', 'Lisbon', '2026-02-11 08:30:00'),
  (3, 'Alan', 'Pune', '2026-03-02 19:45:00'),
  (4, 'Edsger', 'Austin', NULL),
  (5, 'Barbara', 'Pune', '2026-03-20 07:00:00');
SELECT name FROM users WHERE city = 'Pune';
SELECT * FROM users WHERE id = 3;
SELECT name, joined > '2026-02-15' AS late FROM users WHERE city <> 'Lisbon';
