-- Writes made natively and in each browser (chapter 20); the files they
-- leave must be the same bytes.
UPDATE users SET city = 'Cork' WHERE id = 4242;
DELETE FROM posts WHERE author = 17;
INSERT INTO posts VALUES (900001, 4242, '2026-12-07 10:00:00', 'hello from a tab');
