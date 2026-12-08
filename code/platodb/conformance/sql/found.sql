-- Chapter 24: what random SQL found, each case as small as it shrank.
-- 1. An index key holds -0.0 as 0.0 (spec 3.2.3); a covering index scan
-- read a float column from the key and lost the sign the row keeps.
CREATE TABLE t0 (id int PRIMARY KEY, c1 float, c2 int);
INSERT INTO t0 VALUES (1, -0.0, -4), (2, 2.5, -4);
CREATE INDEX t0_i1 ON t0 (c2, c1);
EXPLAIN QUERY PLAN SELECT id, c1 FROM t0 WHERE c2 = -4;
SELECT id, c1 FROM t0 WHERE c2 = -4;
SELECT id, c1 FROM t0 WHERE c2 = -4 AND c1 <= 0.0;
-- 2. GROUP BY an integer constant is a position in the select list, as
-- in SQLite and PostgreSQL; other constants are refused.
CREATE TABLE g (id int PRIMARY KEY, a int, b text);
INSERT INTO g VALUES (1, 1, 'x'), (2, 1, 'y'), (3, 2, 'x');
SELECT a, count(*) FROM g GROUP BY 1;
SELECT b, a, count(*) FROM g GROUP BY 1, 2;
SELECT (-4), count(*) FROM g GROUP BY (-4);
SELECT a, count(*) FROM g GROUP BY 3;
SELECT a, count(*) FROM g GROUP BY 2;
SELECT a, count(*) FROM g GROUP BY 'a';
SELECT * FROM g GROUP BY 1;
-- 3. An UPDATE of an indexed column that a covering index finds (the
-- two-phase update of chapter 14) built each key from registers it had
-- not loaded: 0 rows changed, no error.
CREATE TABLE u (id int, c1 int, c2 text, PRIMARY KEY (c1, id));
INSERT INTO u VALUES (1, -9, ' '), (2, -9, 'ab'), (3, -6, 'b'), (4, 2, 'b');
CREATE INDEX u_i0 ON u (c2);
UPDATE u SET c2 = ('abc' || c2) WHERE ('A' < c2);
SELECT id, c1, c2 FROM u;
SELECT c2 FROM u WHERE c2 >= 'abc';
-- 4. sqllogictest's large run (chapter 24): ALL, the default set
-- quantifier, was read as a column named "all".
SELECT ALL c2 FROM u WHERE id = 4;
SELECT sum(ALL c1), count(ALL c2) FROM u;
