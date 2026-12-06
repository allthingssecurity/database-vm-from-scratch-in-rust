-- Chapter 10's rules, asked of SQLite (run.sh: $SQLITE3 :memory: < sqlite.sql).
-- pg.sql asks PostgreSQL the same questions.
.mode list
.nullvalue NULL
.echo on
SELECT sqlite_version();
-- NULL and three-valued logic (spec 11.2)
SELECT NULL = NULL, NULL AND 0, NULL OR 1, NULL IS NOT NULL;
-- Integers (spec 11.5)
SELECT 9223372036854775807 + 1;
SELECT (-9223372036854775807 - 1) / -1;
SELECT 1 / 0, 1 % 0;
SELECT -7 / 2, -7 % 3;
-- Floats (spec 11.5)
SELECT 0.1 + 0.2, 1.0 / 3, (0.1 + 0.2) + 0.3, 0.1 + (0.2 + 0.3);
SELECT 1e308 * 10, 1e-300 * 1e-300, 1.0 / 0;
SELECT 9e999 - 9e999, -0.0;
-- Casts (spec 11.6)
SELECT CAST(3.5 AS INTEGER), CAST(2.5 AS INTEGER), CAST(-2.5 AS INTEGER);
SELECT CAST(9007199254740993 AS REAL);
-- Comparison and collation (spec 11.3, 11.4)
SELECT 1 < 0.5, 1 < 'a';
SELECT 'Z' < 'a', 'a' < 'B', '1-1' < '11';
SELECT '_' < 'A' COLLATE NOCASE, 'É' = 'é' COLLATE NOCASE;
SELECT length('é'), length(CAST('é' AS BLOB));
