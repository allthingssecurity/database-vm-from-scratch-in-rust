-- Chapter 19: the posts in DuckDB, a column store, from posts.tsv (the
-- social example writes it, in the folder duckdb runs in), and the
-- lineitem example's rows from lineitem.tsv. Run with
-- duckdb -no-agent posts.duckdb < duckdb.sql on a new file: compression
-- happens only in a database on disk, at a checkpoint. Then which
-- encodings DuckDB chose for each column's segments, and the same
-- questions as analytics.sql ("at" is quoted: DuckDB reserves AT).
-- Counts, no timings.
.mode list
CREATE TABLE posts (id int PRIMARY KEY, author int NOT NULL,
  "at" timestamp, text text);
COPY posts FROM 'posts.tsv' (DELIMITER '\t', HEADER false);
CHECKPOINT;
SELECT count(DISTINCT row_group_id) AS row_groups, count(*) AS segments
FROM pragma_storage_info('posts');
SELECT column_name, compression, count(*) AS segments, sum(count) AS rows_
FROM pragma_storage_info('posts')
WHERE segment_type <> 'VALIDITY'
GROUP BY column_name, column_id, compression ORDER BY column_id, compression;
SELECT count(*), min("at"), max("at") FROM posts WHERE text = 'match today';
SELECT count(*), sum(author) FROM posts WHERE "at" >= TIMESTAMP '2026-12-07 00:00:00';
SELECT count(*), max("at") FROM posts WHERE author >= 90000;
SELECT text, count(*) FROM posts WHERE "at" >= TIMESTAMP '2026-12-07 00:00:00'
  GROUP BY text ORDER BY count(*) DESC, text LIMIT 3;
SELECT * FROM posts WHERE id = 1234;
CREATE TABLE lineitem (l_orderkey int, l_partkey int, l_suppkey int,
  l_linenumber int, l_quantity double, l_extendedprice double,
  l_discount double, l_tax double, l_returnflag text, l_linestatus text,
  l_shipdate timestamp, l_commitdate timestamp, l_receiptdate timestamp,
  l_shipinstruct text, l_shipmode text, l_comment text,
  PRIMARY KEY (l_orderkey, l_linenumber));
COPY lineitem FROM 'lineitem.tsv' (DELIMITER '\t', HEADER false);
CHECKPOINT;
SELECT column_name, compression, count(*) AS segments
FROM pragma_storage_info('lineitem')
WHERE segment_type <> 'VALIDITY'
GROUP BY column_name, column_id, compression ORDER BY column_id, compression;
SELECT l_returnflag, l_linestatus, sum(l_quantity) AS sum_qty,
  sum(l_extendedprice) AS sum_base_price,
  sum(l_extendedprice * (1.0 - l_discount)) AS sum_disc_price,
  sum(l_extendedprice * (1.0 - l_discount) * (1.0 + l_tax)) AS sum_charge,
  avg(l_quantity) AS avg_qty, avg(l_extendedprice) AS avg_price,
  avg(l_discount) AS avg_disc, count(*) AS count_order
FROM lineitem WHERE l_shipdate <= TIMESTAMP '1998-09-02 00:00:00'
GROUP BY l_returnflag, l_linestatus ORDER BY l_returnflag, l_linestatus;
SELECT sum(l_extendedprice * l_discount) AS revenue FROM lineitem
WHERE l_shipdate >= TIMESTAMP '1994-01-01 00:00:00'
  AND l_shipdate < TIMESTAMP '1995-01-01 00:00:00'
  AND l_discount >= 0.05 AND l_discount <= 0.07 AND l_quantity < 24.0;
