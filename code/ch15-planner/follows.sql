-- Who follows whom, for the users app's 1,000 users: 2,998 follows.
-- Everyone follows user 1 (a celebrity: 999 followers); each user also
-- follows two others, spread over the rest. The skew is the point.
CREATE TABLE follows (src int, dst int, since timestamp, PRIMARY KEY (src, dst));
INSERT INTO follows SELECT id, 1, joined FROM users WHERE id <> 1;
INSERT INTO follows SELECT id, id % 997 + 2, joined FROM users WHERE id % 997 + 2 <> id;
INSERT INTO follows SELECT id, id * 7 % 991 + 2, joined FROM users WHERE id * 7 % 991 + 2 <> id AND id * 7 % 991 <> id % 997;
