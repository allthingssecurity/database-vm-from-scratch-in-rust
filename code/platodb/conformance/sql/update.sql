-- Chapter 14: UPDATE and DELETE. Each changes the rows WHERE picks, in
-- one transaction, and keeps the indexes in step.
CREATE TABLE posts (id int PRIMARY KEY, author int NOT NULL, title text, likes int);
INSERT INTO posts VALUES (1, 1, 'Hello', 3), (2, 2, 'Notes', 0), (3, 1, 'Again', 7), (4, 3, 'Draft', NULL), (5, 1, 'Third', 1);
CREATE INDEX posts_author ON posts (author);
EXPLAIN UPDATE posts SET likes = likes + 1 WHERE id = 2;
UPDATE posts SET likes = likes + 1 WHERE id = 2;
UPDATE posts SET likes = likes * 2 WHERE author = 1;
SELECT id, likes FROM posts;
-- SET reads the old row: these two swap.
UPDATE posts SET likes = author, author = likes WHERE id = 3;
SELECT * FROM posts WHERE id = 3;
-- An update of the indexed column, found through that index: the keys
-- are collected first (the Halloween problem), then changed.
EXPLAIN UPDATE posts SET author = author + 1 WHERE author = 1;
UPDATE posts SET author = author + 1 WHERE author = 1;
SELECT id, author FROM posts WHERE author = 2;
UPDATE posts SET id = id * 10 WHERE likes > 2;
SELECT id, title FROM posts;
UPDATE posts SET nope = 1;
UPDATE posts SET likes = 'many';
UPDATE posts SET likes = 1, likes = 2;
EXPLAIN DELETE FROM posts WHERE author = 2;
DELETE FROM posts WHERE author = 2;
SELECT id, author FROM posts;
DELETE FROM posts WHERE likes IS NULL OR likes > 100;
DELETE FROM posts;
SELECT count(*) FROM posts;
