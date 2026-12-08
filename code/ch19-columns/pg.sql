-- Chapter 19 in PostgreSQL 19 (rows only): the posts (posts.tsv, which
-- the social example writes) and the lineitem example's rows
-- (lineitem.tsv), in the folder psql runs in; the same questions as
-- analytics.sql and tpch.sql. Run with psql -X -a -d g -f pg.sql.
-- EXPLAIN (ANALYZE, BUFFERS, TIMING OFF) gives counts; \timing gives
-- times, for a Linux machine (see the chapter's LINUX-TIMING notes).
\pset pager off
SELECT version();
SET max_parallel_workers_per_gather = 0;
CREATE TABLE posts (id int PRIMARY KEY, author int NOT NULL,
  at timestamp, text text);
\copy posts FROM 'posts.tsv'
CREATE INDEX posts_author ON posts (author);
CREATE TABLE lineitem (l_orderkey int, l_partkey int, l_suppkey int,
  l_linenumber int, l_quantity float8, l_extendedprice float8,
  l_discount float8, l_tax float8, l_returnflag text, l_linestatus text,
  l_shipdate timestamp, l_commitdate timestamp, l_receiptdate timestamp,
  l_shipinstruct text, l_shipmode text, l_comment text,
  PRIMARY KEY (l_orderkey, l_linenumber));
\copy lineitem FROM 'lineitem.tsv'
VACUUM ANALYZE;
EXPLAIN (ANALYZE, BUFFERS, TIMING OFF, COSTS OFF)
SELECT count(*), min(at), max(at) FROM posts WHERE text = 'match today';
EXPLAIN (ANALYZE, BUFFERS, TIMING OFF, COSTS OFF)
SELECT count(*), sum(author) FROM posts WHERE at >= '2026-12-07 00:00:00';
EXPLAIN (ANALYZE, BUFFERS, TIMING OFF, COSTS OFF)
SELECT l_returnflag, l_linestatus, sum(l_quantity), count(*)
FROM lineitem WHERE l_shipdate <= '1998-09-02'
GROUP BY l_returnflag, l_linestatus ORDER BY l_returnflag, l_linestatus;
\timing on
SELECT count(*), min(at), max(at) FROM posts WHERE text = 'match today';
SELECT count(*), sum(author) FROM posts WHERE at >= '2026-12-07 00:00:00';
SELECT count(*), max(at) FROM posts WHERE author >= 90000;
SELECT text, count(*) FROM posts WHERE at >= '2026-12-07 00:00:00'
  GROUP BY text ORDER BY count(*) DESC, text LIMIT 3;
SELECT l_returnflag, l_linestatus, sum(l_quantity) AS sum_qty,
  sum(l_extendedprice) AS sum_base_price,
  sum(l_extendedprice * (1.0 - l_discount)) AS sum_disc_price,
  sum(l_extendedprice * (1.0 - l_discount) * (1.0 + l_tax)) AS sum_charge,
  avg(l_quantity) AS avg_qty, avg(l_extendedprice) AS avg_price,
  avg(l_discount) AS avg_disc, count(*) AS count_order
FROM lineitem WHERE l_shipdate <= '1998-09-02 00:00:00'
GROUP BY l_returnflag, l_linestatus ORDER BY l_returnflag, l_linestatus;
SELECT sum(l_extendedprice * l_discount) AS revenue FROM lineitem
WHERE l_shipdate >= '1994-01-01 00:00:00'
  AND l_shipdate < '1995-01-01 00:00:00'
  AND l_discount >= 0.05 AND l_discount <= 0.07 AND l_quantity < 24.0;
