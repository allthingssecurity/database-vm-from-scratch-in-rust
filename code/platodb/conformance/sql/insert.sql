-- INSERT: one program writes every row of the VALUES list, in one
-- transaction; a primary key that is there already is an error.
CREATE TABLE users (id int PRIMARY KEY, name text, city text, joined timestamp);
INSERT INTO users VALUES (1, 'Ada', 'Pune', '2026-01-05 10:00:00');
INSERT INTO users VALUES (2, 'Grace', 'Lisbon', '2026-02-11 08:30:00'), (3, 'Alan', 'Pune', timestamp '2026-03-02 19:45:00');
INSERT INTO users (name, id) VALUES ('Barbara', 5);
INSERT INTO users (id, city, name, joined) VALUES (4, 'Austin', 'Edsger', NULL);
INSERT INTO users VALUES (6, 'O''Neil', 'Cork', '2026-04-01');
SELECT * FROM users;
-- Errors: each statement is all or nothing.
INSERT INTO users VALUES (7, 'Kay', 'Pune', NULL), (1, 'Twice', 'Pune', NULL);
SELECT name FROM users WHERE id = 7;
INSERT INTO users VALUES (8, 'Liskov', 'Boston', '2026-01-01', 'extra');
INSERT INTO users (id, name) VALUES (8);
INSERT INTO users (id, nmae) VALUES (8, 'x');
INSERT INTO users (id, id) VALUES (8, 9);
INSERT INTO users VALUES ('eight', 'x', 'y', NULL);
INSERT INTO users VALUES (8, 'x', 'y', 42);
INSERT INTO users VALUES (8, 'x', 'y', '2026-02-30');
INSERT INTO users VALUES (8, 'x', 'y', 'soon');
INSERT INTO users VALUES (9223372036854775808, 'x', 'y', NULL);
INSERT INTO nobody VALUES (1);
INSERT INTO users VALUES (7, 'Short');
INSERT INTO users VALUES (8, 'a'), (9);
SELECT id, name FROM users WHERE id >= 6;
-- Key columns only: the row is empty.
CREATE TABLE tags (tag text PRIMARY KEY);
INSERT INTO tags VALUES ('rust'), ('sql');
SELECT tag FROM tags;
