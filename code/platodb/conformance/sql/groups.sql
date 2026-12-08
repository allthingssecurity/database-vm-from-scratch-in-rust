-- Chapter 23: GROUP BY in a group table (hash aggregation) when the
-- groups the planner expects fit in query memory, else in a sorter;
-- ORDER BY with a constant LIMIT in a top-N sorter. Either way the
-- rows are the sorter's: groups in key order, each group's values from
-- its first row, ties in arrival order.
CREATE TABLE sales (id int PRIMARY KEY, region text, flag text, qty int, price float);
INSERT INTO sales VALUES (1, 'north', 'A', 3, 1.5), (2, 'south', 'B', 5, 0.1), (3, 'north', 'A', 2, 0.2), (4, NULL, 'B', 7, -0.0), (5, 'east', NULL, NULL, 0.0), (6, 'south', 'B', 1, 0.3), (7, NULL, 'A', 4, NULL), (8, 'north', 'B', 6, 1e308), (9, 'east', 'A', 9, 1e308), (10, 'south', 'A', 2, 0.7);
EXPLAIN QUERY PLAN SELECT region, count(*) FROM sales GROUP BY region;
ANALYZE;
EXPLAIN QUERY PLAN SELECT region, count(*) FROM sales GROUP BY region;
EXPLAIN SELECT region, count(*) FROM sales GROUP BY region;
SELECT region, count(*), count(qty), sum(qty), avg(qty), min(price), max(price) FROM sales GROUP BY region;
SELECT region, flag, sum(qty) FROM sales GROUP BY region, flag;
SELECT flag, sum(price) FROM sales GROUP BY flag;
SELECT price, count(*) FROM sales GROUP BY price;
SELECT region, sum(qty) AS s FROM sales GROUP BY region HAVING sum(qty) > 8;
SELECT region, avg(price) FROM sales GROUP BY region ORDER BY 2 DESC NULLS LAST LIMIT 2;
SELECT qty % 2, count(*), sum(id) FROM sales GROUP BY qty % 2;
SELECT region, sum(price * 10.0) FROM sales GROUP BY region;
SELECT region, sum(qty * 4611686018427387904) FROM sales GROUP BY region;
SELECT region FROM sales WHERE id > 100 GROUP BY region;
EXPLAIN QUERY PLAN SELECT id, price FROM sales ORDER BY price DESC, id LIMIT 3;
SELECT id, price FROM sales ORDER BY price DESC, id LIMIT 3;
SELECT id, qty FROM sales ORDER BY qty LIMIT 4;
SELECT id, region FROM sales ORDER BY region LIMIT 2 OFFSET 7;
SELECT id FROM sales ORDER BY flag LIMIT 3 OFFSET 20;
SELECT id FROM sales ORDER BY id LIMIT 0;
SELECT region, count(*) FROM sales GROUP BY region ORDER BY 2 DESC, 1 LIMIT 1;
EXPLAIN QUERY PLAN SELECT id FROM sales ORDER BY id LIMIT $1;
