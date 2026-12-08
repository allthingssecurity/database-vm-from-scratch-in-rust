-- Chapter 19: two questions derived from TPC-H's Q1 (pricing summary)
-- and Q6 (revenue change), on the lineitem example's table. Floats
-- stand in for TPC-H's decimals. run.sh runs each line, first on the
-- rows, then on the column copy. Derived from the TPC-H benchmark and
-- as such not comparable to published TPC-H results.
SELECT l_returnflag, l_linestatus, sum(l_quantity) AS sum_qty, sum(l_extendedprice) AS sum_base_price, sum(l_extendedprice * (1.0 - l_discount)) AS sum_disc_price, sum(l_extendedprice * (1.0 - l_discount) * (1.0 + l_tax)) AS sum_charge, avg(l_quantity) AS avg_qty, avg(l_extendedprice) AS avg_price, avg(l_discount) AS avg_disc, count(*) AS count_order FROM lineitem WHERE l_shipdate <= TIMESTAMP '1998-09-02 00:00:00' GROUP BY l_returnflag, l_linestatus ORDER BY l_returnflag, l_linestatus
SELECT sum(l_extendedprice * l_discount) AS revenue FROM lineitem WHERE l_shipdate >= TIMESTAMP '1994-01-01 00:00:00' AND l_shipdate < TIMESTAMP '1995-01-01 00:00:00' AND l_discount >= 0.05 AND l_discount <= 0.07 AND l_quantity < 24.0
