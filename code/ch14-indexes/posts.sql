-- 2,000 posts for the users app's 1,000 users: each user's id gives one
-- post and one reply, so authors 1 to 100 have 20 posts each.
CREATE TABLE posts (id int PRIMARY KEY, author int NOT NULL, title text, likes int);
INSERT INTO posts SELECT id, id % 100 + 1, 'post ' || id, id % 7 FROM users;
INSERT INTO posts SELECT id + 1000, id % 100 + 1, 'reply ' || id, id % 5 FROM users;
