-- Chapter 10's rules, asked of PostgreSQL (psql -X -f pg.sql). Each
-- statement is echoed before its result; an error ends only its own
-- statement. sqlite.sql asks SQLite the same questions.
\pset null NULL
\pset format unaligned
\pset tuples_only on
\set ECHO queries
SELECT version();
-- NULL and three-valued logic (spec 11.2)
SELECT NULL = NULL, NULL AND false, NULL OR true, NULL IS DISTINCT FROM NULL;
-- Integers (spec 11.5)
SELECT 9223372036854775807::bigint + 1;
SELECT (-9223372036854775808)::bigint / -1;
SELECT (-9223372036854775808)::bigint % -1;
SELECT 1 / 0;
SELECT -7 / 2, -7 % 3;
-- Floats (spec 11.5)
SELECT 0.1::float8 + 0.2, 1::float8 / 3, (0.1::float8 + 0.2) + 0.3, 0.1::float8 + (0.2::float8 + 0.3);
SELECT 1e308::float8 * 10;
SELECT 1e-300::float8 * 1e-300::float8;
SELECT 1::float8 / 0;
SELECT 'Infinity'::float8 - 'Infinity'::float8, '-0'::float8, 'NaN'::float8 > 'Infinity'::float8;
-- Casts (spec 11.6)
SELECT 3.5::float8::bigint, 2.5::float8::bigint, (-2.5)::float8::bigint;
SELECT 'NaN'::float8::bigint;
SELECT 9007199254740993::bigint::float8;
-- Comparison and collation (spec 11.3, 11.4)
SELECT 1 < 0.5::float8;
SELECT 1 < 'a';
SELECT 'Z' < 'a' COLLATE "C", 'a' < 'B' COLLATE "C", '1-1' < '11' COLLATE "C";
SELECT 'Z' < 'a' COLLATE "en_US", 'a' < 'B' COLLATE "en_US", '1-1' < '11' COLLATE "en_US";
SELECT length('é'), octet_length('é');
