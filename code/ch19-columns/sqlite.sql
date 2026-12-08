-- Chapter 19: the same questions in SQLite, on the rows the social
-- example wrote (social-sqlite.sql). SQLite keeps rows only; .stats
-- vmstep prints the virtual machine's steps for each statement. Then
-- Q1 and Q6 on lineitem (sqlite-load.sql loads it).
.headers off
.stats vmstep
SELECT count(*), min(at), max(at) FROM posts WHERE text = 'match today';
SELECT count(*), sum(author) FROM posts WHERE at >= '2026-12-07 00:00:00';
SELECT count(*), max(at) FROM posts WHERE author >= 90000;
SELECT text, count(*) FROM posts WHERE at >= '2026-12-07 00:00:00'
  GROUP BY text ORDER BY count(*) DESC, text LIMIT 3;
SELECT * FROM posts WHERE id = 1234;
.print -- Q1 and Q6, derived from TPC-H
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
.stats off
.print -- the plans
EXPLAIN QUERY PLAN SELECT count(*), max(at) FROM posts WHERE author >= 90000;
EXPLAIN QUERY PLAN SELECT count(*), sum(author) FROM posts
  WHERE at >= '2026-12-07 00:00:00';
