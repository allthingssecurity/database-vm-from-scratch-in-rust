-- CREATE TABLE: the table becomes a keyspace whose key is the primary
-- key; its catalog entry keeps the definition (spec 5.2, 13.4).
CREATE TABLE users (id int PRIMARY KEY, name text, city text, joined timestamp);
CREATE TABLE follows (follower int, followee int, since timestamp, PRIMARY KEY (follower, followee));
CREATE TABLE tags (tag text PRIMARY KEY);
CREATE TABLE Mixed (ID integer PRIMARY KEY, "Score" double precision, ok boolean, raw bytea, label varchar);
EXPLAIN CREATE TABLE posts (id int PRIMARY KEY, author int, body text);
SELECT * FROM mixed;
-- What a table needs, and the errors when it lacks it.
CREATE TABLE users (id int PRIMARY KEY);
-- Chapter 22: a table without a primary key gets a hidden rowid key
-- (spec 5.2), so a column may not take that name.
CREATE TABLE t (a int, b text, rowid int);
CREATE TABLE t (a int PRIMARY KEY, b text PRIMARY KEY);
CREATE TABLE t (a int PRIMARY KEY, a text);
CREATE TABLE t (a int, PRIMARY KEY (b));
CREATE TABLE t (a int, PRIMARY KEY (a, a));
CREATE TABLE t (a money PRIMARY KEY);
CREATE TABLE t (a int PRIMARY KEY,);
CREATE TABLE select (a int PRIMARY KEY);
CREATE TABLE "select" (a int PRIMARY KEY);
