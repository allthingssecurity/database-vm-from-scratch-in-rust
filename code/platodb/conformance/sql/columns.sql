-- Chapter 19: a column copy. A table WITH (layout = columnar) keeps its
-- rows a second time, column by column, in groups of up to 1,024 rows,
-- each column of a group one compressed chunk (spec 3.4, 5.7). Every
-- write keeps the copy in step, in the same transaction; a query that
-- reads few columns of many rows reads the copy instead of the rows.
CREATE TABLE m (id int PRIMARY KEY, sensor int, at timestamp, v float, note text) WITH (layout = columnar);
INSERT INTO m VALUES (1, 7, TIMESTAMP '2026-11-23 00:00:00', 1.5, 'ok'), (2, 7, TIMESTAMP '2026-11-23 01:00:00', 2.5, 'ok'), (3, 8, TIMESTAMP '2026-11-23 02:00:00', NULL, 'late'), (4, 9, TIMESTAMP '2026-11-23 03:00:00', -0.0, NULL), (5, 7, TIMESTAMP '2026-11-23 04:00:00', 4.0, 'ok');
-- All aggregates folded a column at a time: NULLs skipped, avg a float.
SELECT count(*), count(v), sum(v), min(v), max(v), avg(v) FROM m;
EXPLAIN QUERY PLAN SELECT count(*), sum(v) FROM m WHERE sensor = 7;
SELECT count(*), sum(v) FROM m WHERE sensor = 7;
-- A batch filter on a timestamp, and the rows it selected one by one.
SELECT id, note FROM m WHERE at >= TIMESTAMP '2026-11-23 02:00:00' ORDER BY id;
EXPLAIN QUERY PLAN SELECT id, note FROM m WHERE at >= TIMESTAMP '2026-11-23 02:00:00' AND note <> 'ok';
SELECT id, note FROM m WHERE at >= TIMESTAMP '2026-11-23 02:00:00' AND note <> 'ok';
-- A filter no batch can take (an expression), tested row by row.
SELECT id FROM m WHERE sensor + 1 = 8 ORDER BY id;
SELECT sensor, count(*), max(at) FROM m GROUP BY sensor ORDER BY sensor;
-- The program: the column cursor, its group loop and its folds.
EXPLAIN SELECT count(*), sum(v) FROM m WHERE sensor = 7;
-- Run: the loop ran once a group, and what the cursor read.
EXPLAIN ANALYZE SELECT count(*), sum(v) FROM m WHERE sensor = 7;
-- Writes keep the copy: a key that moves leaves its place in the copy.
UPDATE m SET id = 10 WHERE id = 1;
UPDATE m SET v = 8.0 WHERE sensor = 8;
DELETE FROM m WHERE id = 2;
SELECT * FROM m ORDER BY id;
SELECT sum(v) FROM m;
-- An int sum that overflows fails as the row-by-row sum does.
CREATE TABLE big (id int PRIMARY KEY, n int) WITH (layout = columnar);
INSERT INTO big VALUES (1, 9223372036854775000), (2, 9223372036854775000);
SELECT sum(n) FROM big;
SELECT max(n) FROM big WHERE n > 0;
-- The copy is not a table, and only its table writes it.
SELECT * FROM m_columns;
INSERT INTO m_columns VALUES (1);
CREATE TABLE bad (id int PRIMARY KEY) WITH (layout = sideways);
-- The layout is kept in the definition, and can change.
EXPLAIN ALTER TABLE m SET (layout = rows);
ALTER TABLE m SET (layout = rows);
EXPLAIN QUERY PLAN SELECT count(*) FROM m;
ALTER TABLE m SET (layout = columnar);
SELECT count(*), sum(sensor) FROM m;
ALTER TABLE m SET (layout = auto);
SELECT count(*) FROM m;
DROP TABLE m;
SELECT * FROM m_columns;
