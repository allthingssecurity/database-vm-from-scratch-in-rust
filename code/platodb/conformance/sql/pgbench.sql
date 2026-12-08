-- Chapter 22: what pgbench -i -I dtGp and its TPC-B-like script send
-- (spec 13.4.9): DROP TABLE IF EXISTS of a list, char(n) and WITH
-- (fillfactor), tables without a primary key (a hidden rowid key, spec
-- 5.2), TRUNCATE, generate_series in FROM, ALTER TABLE ... ADD PRIMARY
-- KEY, and CURRENT_TIMESTAMP.
DROP TABLE IF EXISTS pgbench_accounts, pgbench_branches, pgbench_history, pgbench_tellers;
CREATE TABLE pgbench_history (tid int, bid int, aid int, delta int, mtime timestamp, filler char(22));
CREATE TABLE pgbench_tellers (tid int not null, bid int, tbalance int, filler char(84)) WITH (fillfactor=100);
CREATE TABLE pgbench_branches (bid int not null, bbalance int, filler character varying(88)) WITH (fillfactor = 100, layout = rows);
TRUNCATE TABLE pgbench_branches, pgbench_history, pgbench_tellers;
INSERT INTO pgbench_branches (bid, bbalance) SELECT bid, 0 FROM generate_series(1, 2) AS bid;
INSERT INTO pgbench_tellers (tid, bid, tbalance) SELECT tid, (tid - 1) / 10 + 1, 0 FROM generate_series(1, 20) AS tid;
SELECT count(*), sum(bid), min(tid), max(tid) FROM pgbench_tellers;
EXPLAIN QUERY PLAN SELECT g FROM generate_series(3, 5) g;
SELECT g FROM generate_series(3, 5) g;
SELECT g FROM generate_series(5, 3) g;
SELECT a, b FROM generate_series(1, 2) a, generate_series(1, 2) b ORDER BY b, a;
SELECT g FROM generate_series(1, 3 + 1) g;
ALTER TABLE pgbench_branches ADD PRIMARY KEY (bid);
EXPLAIN ALTER TABLE pgbench_tellers ADD PRIMARY KEY (tid);
ALTER TABLE pgbench_tellers ADD PRIMARY KEY (tid);
ALTER TABLE pgbench_tellers ADD PRIMARY KEY (tid);
UPDATE pgbench_tellers SET tbalance = tbalance + -359 WHERE tid = 8;
INSERT INTO pgbench_history (tid, bid, aid, delta, mtime) VALUES (8, 1, 21761, -359, CURRENT_TIMESTAMP);
INSERT INTO pgbench_history (tid, bid, aid, delta, mtime) VALUES (9, 1, 5, 7, now());
SELECT rowid, tid, delta, mtime FROM pgbench_history;
SELECT * FROM pgbench_history;
INSERT INTO pgbench_history (rowid, tid) VALUES (7, 1);
UPDATE pgbench_history SET rowid = 5;
DELETE FROM pgbench_history WHERE rowid = 1;
INSERT INTO pgbench_history (tid) VALUES (10);
SELECT rowid, tid FROM pgbench_history;
-- A key that is NULL or twice: PostgreSQL's errors, and nothing changes.
ALTER TABLE pgbench_history ADD PRIMARY KEY (aid);
ALTER TABLE pgbench_history ADD PRIMARY KEY (bid);
CREATE TABLE twice (a int, b int);
INSERT INTO twice VALUES (1, 1), (2, 1), (2, 2);
ALTER TABLE twice ADD PRIMARY KEY (a);
ALTER TABLE twice ADD PRIMARY KEY (a, b);
SELECT * FROM twice;
CREATE INDEX twice_b ON twice (b);
CREATE TABLE indexed (a int, b int);
CREATE INDEX indexed_b ON indexed (b);
ALTER TABLE indexed ADD PRIMARY KEY (a);
TRUNCATE pgbench_tellers;
SELECT count(*) FROM pgbench_tellers;
TRUNCATE nowhere;
DROP TABLE nowhere;
DROP TABLE IF EXISTS nowhere, twice;
