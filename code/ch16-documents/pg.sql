-- Chapter 16's documents in PostgreSQL 19: the same 100,000 profiles
-- as jsonb, queried by path without an index, with an expression index
-- on the path, and with a GIN index; JSON_TABLE; the profiles shredded
-- into two tables; and the SQL/JSON answers platodb follows, one by one.
-- Write the profiles first, from code/platodb (README.md):
--   cargo run --release --example profiles -- p.db 100000 p.sql profiles-pg.tsv
--   psql -X -a -f pg.sql      (in the folder that holds profiles-pg.tsv)
-- EXPLAIN runs with ANALYZE and BUFFERS and without timings, so its
-- output is estimates ("rows=") and counts ("actual ... rows=").
\set VERBOSITY verbose
SELECT version();
DROP TABLE IF EXISTS profiles, cities, people, links;
CREATE TABLE profiles (id int PRIMARY KEY, doc jsonb NOT NULL)
  WITH (autovacuum_enabled = off);
\copy profiles FROM 'profiles-pg.tsv'
VACUUM profiles;
-- The documents: as text, as jsonb, and the table's pages (8 KiB each).
SELECT count(*), sum(octet_length(doc::text)) AS text_bytes,
  sum(pg_column_size(doc)) AS jsonb_bytes FROM profiles;
SELECT pg_relation_size('profiles') / 8192 AS heap_pages,
  pg_relation_size('profiles_pkey') / 8192 AS pkey_pages;
SELECT doc FROM profiles WHERE id = 1;
-- By path, no index.
EXPLAIN (ANALYZE, BUFFERS, TIMING OFF, SUMMARY OFF)
  SELECT JSON_VALUE(doc, '$.name') FROM profiles
  WHERE JSON_VALUE(doc, '$.handle') = 'raan4242';
EXPLAIN (ANALYZE, BUFFERS, TIMING OFF, SUMMARY OFF)
  SELECT count(*) FROM profiles WHERE JSON_VALUE(doc, '$.city') = 'Tartu';
-- An expression index on each path, then ANALYZE.
CREATE INDEX profiles_handle ON profiles (JSON_VALUE(doc, '$.handle'));
CREATE INDEX profiles_city ON profiles ((JSON_VALUE(doc, '$.city')));
ANALYZE profiles;
SELECT relname, relpages, reltuples FROM pg_class
  WHERE relname LIKE 'profiles%' ORDER BY 1;
EXPLAIN (ANALYZE, BUFFERS, TIMING OFF, SUMMARY OFF)
  SELECT JSON_VALUE(doc, '$.name') FROM profiles
  WHERE JSON_VALUE(doc, '$.handle') = 'raan4242';
EXPLAIN (ANALYZE, BUFFERS, TIMING OFF, SUMMARY OFF)
  SELECT count(*) FROM profiles WHERE JSON_VALUE(doc, '$.city') = 'Tartu';
-- The same path written with the ->> operator is another expression.
EXPLAIN (ANALYZE, BUFFERS, TIMING OFF, SUMMARY OFF)
  SELECT count(*) FROM profiles WHERE doc ->> 'city' = 'Tartu';
-- ANALYZE keeps statistics for an index's expression, under the index.
SELECT tablename, attname, null_frac, n_distinct, most_common_vals
  FROM pg_stats WHERE tablename = 'profiles_city';
-- A GIN index: every key and value of every document.
CREATE INDEX profiles_gin ON profiles USING gin (doc jsonb_path_ops);
SELECT pg_relation_size('profiles_gin') / 8192 AS gin_pages;
EXPLAIN (ANALYZE, BUFFERS, TIMING OFF, SUMMARY OFF)
  SELECT count(*) FROM profiles WHERE doc @> '{"city": "Tartu"}';
EXPLAIN (ANALYZE, BUFFERS, TIMING OFF, SUMMARY OFF)
  SELECT count(*) FROM profiles WHERE doc @> '{"links": [{"kind": "mastodon"}]}';
EXPLAIN (ANALYZE, BUFFERS, TIMING OFF, SUMMARY OFF)
  SELECT count(*) FROM profiles WHERE doc @? '$.links[*] ? (@.kind == "mastodon")';
EXPLAIN (ANALYZE, BUFFERS, TIMING OFF, SUMMARY OFF)
  SELECT count(*) FROM profiles
  WHERE JSON_EXISTS(doc, '$.links ? (@.kind == "mastodon")');
-- JSON_TABLE: the links as rows.
EXPLAIN (COSTS OFF)
  SELECT jt.kind, count(*) FROM profiles p,
  JSON_TABLE(p.doc, '$.links[*]' COLUMNS (kind text PATH '$.kind')) jt
  GROUP BY jt.kind;
SELECT jt.kind, count(*) FROM profiles p,
  JSON_TABLE(p.doc, '$.links[*]' COLUMNS (kind text PATH '$.kind')) jt
  GROUP BY jt.kind ORDER BY 1;
-- A document and a table in one query.
CREATE TABLE cities (name text PRIMARY KEY, country text);
INSERT INTO cities VALUES ('Pune', 'India'), ('Lisbon', 'Portugal'),
  ('Austin', 'USA'), ('Nairobi', 'Kenya'), ('Osaka', 'Japan'),
  ('Recife', 'Brazil'), ('Cork', 'Ireland'), ('Tartu', 'Estonia');
SELECT c.country, count(*) FROM profiles p
  JOIN cities c ON c.name = JSON_VALUE(p.doc, '$.city')
  GROUP BY c.country ORDER BY 2 DESC;
-- Shredded: the same profiles as rows of two tables.
CREATE TABLE people (id int PRIMARY KEY, handle text, name text,
  city text, age int) WITH (autovacuum_enabled = off);
INSERT INTO people SELECT id, JSON_VALUE(doc, '$.handle'),
  JSON_VALUE(doc, '$.name'), JSON_VALUE(doc, '$.city'),
  JSON_VALUE(doc, '$.age' RETURNING int) FROM profiles;
CREATE TABLE links (id int, n int, kind text, url text,
  PRIMARY KEY (id, n)) WITH (autovacuum_enabled = off);
INSERT INTO links SELECT p.id, jt.n, jt.kind, jt.url FROM profiles p,
  JSON_TABLE(p.doc, '$.links[*]' COLUMNS (n FOR ORDINALITY,
  kind text PATH '$.kind', url text PATH '$.url')) jt;
VACUUM people, links;
SELECT relname, pg_relation_size(oid) / 8192 AS pages FROM pg_class
  WHERE relname IN ('profiles', 'people', 'links', 'people_pkey',
  'links_pkey') ORDER BY 1;
SELECT count(*) FILTER (WHERE age IS NULL) AS no_age,
  count(*) FILTER (WHERE city IS NULL) AS no_city FROM people;
-- SQL/JSON, answer by answer.
SELECT JSON_VALUE(jsonb '{"a": 2.5}', '$.a' RETURNING int) AS v25,
  JSON_VALUE(jsonb '{"a": "40"}', '$.a' RETURNING int) AS s40,
  JSON_VALUE(jsonb '{"a": 1.0}', '$.a' RETURNING int) AS v10,
  JSON_VALUE(jsonb '{"a": 31}', '$.a' RETURNING float) AS f31;
SELECT JSON_VALUE(jsonb '{"a": 2.5}', '$.a' RETURNING int ERROR ON ERROR);
SELECT JSON_VALUE(jsonb '{"a": [1]}', '$.a' ERROR ON ERROR);
SELECT JSON_VALUE(jsonb '{"a": 1}', 'strict $.b' ERROR ON ERROR);
SELECT JSON_VALUE(jsonb '{"a": 1}', 'lax $.b' ERROR ON ERROR);
SELECT JSON_VALUE(jsonb '{"a": 1}', '$.b' ERROR ON EMPTY);
SELECT JSON_VALUE(jsonb '{"a": [1, 2]}', '$.a[*]' ERROR ON ERROR);
SELECT JSON_QUERY(jsonb '{"t": ["a", "b"]}', '$.t[*]') AS no_wrapper,
  JSON_QUERY(jsonb '{"t": ["a", "b"]}', '$.t[*]' WITH WRAPPER) AS wrapped,
  JSON_QUERY(jsonb '{"t": [7]}', '$.t[*]' WITH CONDITIONAL WRAPPER) AS cond1,
  JSON_QUERY(jsonb '{"t": [7]}', '$.t[*]' WITH UNCONDITIONAL WRAPPER) AS uncond1,
  JSON_QUERY(jsonb '{"t": []}', '$.t[*]' WITH CONDITIONAL WRAPPER) AS cond0,
  JSON_QUERY(jsonb '{"t": []}', '$.t[*]' WITH UNCONDITIONAL WRAPPER) AS uncond0;
SELECT JSON_QUERY(jsonb '{"t": ["a", "b"]}', '$.t[*]' ERROR ON ERROR);
SELECT JSON_QUERY(jsonb '{"t": 1}', '$.s' RETURNING text EMPTY OBJECT ON EMPTY);
SELECT JSON_EXISTS(jsonb '{"l": []}', 'strict $.l[5]') AS strict5,
  JSON_EXISTS(jsonb '{"l": []}', 'lax $.l[5]') AS lax5;
SELECT JSON_EXISTS(jsonb '{"l": []}', 'strict $.l[5]' ERROR ON ERROR);
SELECT JSON_QUERY(jsonb '{"name": "Cy", "city": "Pune", "links": []}', '$.*' WITH WRAPPER);
SELECT jsonb '{"b": 1, "a": [true, null, 1e2, "x"], "b": 2}' AS dup,
  json '{"b": 1, "b": 2}' AS json_keeps;
SELECT JSON_QUERY(jsonb '{"l": [{"k": "g", "u": 1}, {"k": "b"}]}',
  '$.l ? (@.k != "b" && exists (@.u)).u' WITH WRAPPER) AS filt,
  JSON_QUERY(jsonb '{"l": [{"k": "g"}, {"k": "b"}]}', '$.l.k' WITH WRAPPER) AS lax,
  JSON_QUERY(jsonb '{"l": [{"k": "g"}, {"k": "b"}]}', 'strict $.l.k' WITH WRAPPER) AS strict;
SELECT * FROM JSON_TABLE(jsonb '[1, "2", 3.5, {"a": 1}, null]', '$[*]'
  COLUMNS (i FOR ORDINALITY, v int PATH '$', t text PATH '$',
  j jsonb PATH '$', a bool EXISTS PATH '$.a'));
SELECT JSON_VALUE(jsonb '{"a": 1}', '$.a[');
