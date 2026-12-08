-- Chapter 16: documents. A collection is a table (id int, doc json);
-- a json value is a document's binary encoding (spec 3.3), printed as
-- JSON text with its keys sorted. SQL/JSON's JSON_VALUE, JSON_QUERY,
-- JSON_EXISTS and JSON_TABLE read paths of it; a path index holds one
-- path's value per document.
CREATE COLLECTION profiles;
INSERT INTO profiles VALUES (1, '{"name": "Kalo", "city": "Pune", "age": 31, "tags": ["rust", "go"], "links": [{"kind": "github", "url": "g/kalo"}, {"kind": "blog", "url": "b/kalo"}]}'), (2, '{"name": "Ada", "city": "Oslo", "age": "40", "links": []}'), (3, '{"name": "Bo", "age": 2.5, "settings": {"theme": "dark"}}'), (4, '{"name": "Cy", "city": "Pune", "links": [{"kind": "github", "url": "g/cy"}]}');
SELECT * FROM profiles WHERE id = 3;
INSERT INTO profiles VALUES (5, '{"name": }');
INSERT INTO profiles VALUES (5, NULL);
SELECT JSON '{"b": 1, "a": [true, null, 1e2, "xé"], "b": 2}', CAST('[1, 2]' AS json), CAST(JSON '{"a": 1}' AS text);
SELECT length(CAST(doc AS bytes)), length(CAST(doc AS text)) FROM profiles WHERE id = 1;
-- JSON_VALUE: one scalar, as text unless RETURNING says otherwise.
SELECT id, JSON_VALUE(doc, '$.name'), JSON_VALUE(doc, '$.age' RETURNING int), JSON_VALUE(doc, '$.age' RETURNING float) FROM profiles;
SELECT JSON_VALUE(doc, '$.tags'), JSON_VALUE(doc, '$.tags[1]'), JSON_VALUE(doc, '$.links[*].kind') FROM profiles WHERE id = 1;
SELECT JSON_VALUE(doc, '$.city' DEFAULT 'nowhere' ON EMPTY), JSON_VALUE(doc, '$.age' RETURNING int DEFAULT -1 ON ERROR) FROM profiles WHERE id = 3;
SELECT JSON_VALUE(doc, '$.age' RETURNING int ERROR ON ERROR) FROM profiles WHERE id = 3;
SELECT JSON_VALUE(doc, 'strict $.city' ERROR ON ERROR) FROM profiles WHERE id = 3;
SELECT JSON_VALUE(doc, 'lax $.city' ERROR ON ERROR) FROM profiles WHERE id = 3;
SELECT JSON_VALUE(doc, '$.tags' ERROR ON ERROR) FROM profiles WHERE id = 1;
SELECT JSON_VALUE(doc, '$.city' ERROR ON EMPTY) FROM profiles;
EXPLAIN SELECT JSON_VALUE(doc, '$.name') FROM profiles WHERE id = 2;
-- JSON_QUERY: a part of the document, as json; JSON_EXISTS: is there one.
SELECT id, JSON_QUERY(doc, '$.links[*].url' WITH WRAPPER), JSON_QUERY(doc, '$.links[0]'), JSON_QUERY(doc, '$.tags[*]' WITH CONDITIONAL WRAPPER) FROM profiles;
SELECT JSON_QUERY(doc, '$.tags[*]') FROM profiles WHERE id = 1;
SELECT JSON_QUERY(doc, '$.tags[*]' ERROR ON ERROR) FROM profiles WHERE id = 1;
SELECT JSON_QUERY(doc, '$.settings' RETURNING text EMPTY OBJECT ON EMPTY) FROM profiles WHERE id = 2;
SELECT id FROM profiles WHERE JSON_EXISTS(doc, '$.links ? (@.kind == "github")');
SELECT id, JSON_EXISTS(doc, '$.settings.theme'), JSON_EXISTS(doc, 'strict $.links[5]'), JSON_EXISTS(doc, 'lax $.links[5]') FROM profiles WHERE id = 1;
SELECT JSON_EXISTS(doc, 'strict $.links[5]' ERROR ON ERROR) FROM profiles WHERE id = 1;
SELECT id FROM profiles WHERE JSON_EXISTS(doc, '$ ? (@.age > 30)');
-- Filters, lax and strict.
SELECT JSON_QUERY(doc, '$.links ? (@.kind != "blog" && exists (@.url)).url' WITH WRAPPER), JSON_QUERY(doc, '$.links.kind' WITH WRAPPER), JSON_QUERY(doc, 'strict $.links.kind' WITH WRAPPER) FROM profiles WHERE id = 1;
SELECT JSON_VALUE(doc, '$.links[last].url'), JSON_QUERY(doc, '$.tags[0 to last]' WITH WRAPPER), JSON_QUERY(doc, '$.*' WITH WRAPPER) FROM profiles WHERE id = 4;
SELECT JSON_VALUE(doc, '$.links[') FROM profiles;
-- JSON_TABLE: the items of a path as rows, joined to their document.
SELECT p.id, jt.n, jt.kind, jt.url FROM profiles p, JSON_TABLE(p.doc, '$.links[*]' COLUMNS (n FOR ORDINALITY, kind text PATH '$.kind', url text)) AS jt ORDER BY 1, 2;
EXPLAIN QUERY PLAN SELECT jt.kind, count(*) FROM profiles p, JSON_TABLE(p.doc, '$.links[*]' COLUMNS (kind text)) jt WHERE jt.kind <> 'blog' GROUP BY jt.kind;
SELECT jt.kind, count(*) FROM profiles p, JSON_TABLE(p.doc, '$.links[*]' COLUMNS (kind text)) jt WHERE jt.kind <> 'blog' GROUP BY jt.kind;
SELECT * FROM JSON_TABLE('[1, "2", 3.5, {"a": 1}, null]', '$[*]' COLUMNS (i FOR ORDINALITY, v int PATH '$', t text PATH '$', j json PATH '$', a bool EXISTS PATH '$.a'));
SELECT * FROM JSON_TABLE(1, '$' COLUMNS (v int));
-- A document and a table in one statement, one program.
CREATE TABLE cities (name text PRIMARY KEY, country text);
INSERT INTO cities VALUES ('Pune', 'India'), ('Oslo', 'Norway');
EXPLAIN QUERY PLAN SELECT JSON_VALUE(p.doc, '$.name'), c.country FROM profiles p, cities c WHERE c.name = JSON_VALUE(p.doc, '$.city') ORDER BY 1;
SELECT JSON_VALUE(p.doc, '$.name'), c.country FROM profiles p, cities c WHERE c.name = JSON_VALUE(p.doc, '$.city') ORDER BY 1;
-- A path index: JSON_VALUE's value per document, in an index's key.
EXPLAIN QUERY PLAN SELECT id FROM profiles WHERE JSON_VALUE(doc, '$.city') = 'Pune';
CREATE INDEX profiles_city ON profiles (JSON_VALUE(doc, '$.city'));
EXPLAIN SELECT id FROM profiles WHERE JSON_VALUE(doc, '$.city') = 'Pune';
SELECT id FROM profiles WHERE JSON_VALUE(doc, '$.city') = 'Pune';
SELECT id FROM profiles WHERE JSON_VALUE(doc, 'lax $."city"') = 'Pune';
EXPLAIN QUERY PLAN SELECT id FROM profiles WHERE JSON_VALUE(doc, '$.city' RETURNING text DEFAULT 'x' ON EMPTY) = 'Pune';
CREATE INDEX profiles_age ON profiles (JSON_VALUE(doc, '$.age' RETURNING int));
SELECT id, JSON_VALUE(doc, '$.age' RETURNING int) FROM profiles WHERE JSON_VALUE(doc, '$.age' RETURNING int) > 30;
EXPLAIN INSERT INTO profiles VALUES (5, '{"city": "Lima", "age": 5}');
INSERT INTO profiles VALUES (5, '{"city": "Lima", "age": 5}');
UPDATE profiles SET doc = '{"name": "Cy", "city": "Oslo"}' WHERE JSON_VALUE(doc, '$.city') = 'Pune' AND id = 4;
DELETE FROM profiles WHERE JSON_VALUE(doc, '$.city') = 'Lima';
SELECT id, JSON_VALUE(doc, '$.city') FROM profiles WHERE JSON_VALUE(doc, '$.city') IS NOT NULL ORDER BY 2, 1;
CREATE INDEX bad ON profiles (JSON_QUERY(doc, '$.tags'));
CREATE INDEX bad ON profiles (JSON_VALUE(doc, '$.city' DEFAULT 'x' ON EMPTY));
CREATE INDEX bad ON profiles (JSON_VALUE(id, '$.city'));
CREATE INDEX bad ON profiles (length(doc));
-- Errors the binder finds.
SELECT JSON_VALUE(id, '$.a') FROM profiles;
SELECT JSON_VALUE(doc, '$.a' RETURNING json) FROM profiles;
SELECT JSON_QUERY(doc, '$.a' RETURNING int) FROM profiles;
SELECT JSON_EXISTS(doc, '$.a' DEFAULT 1 ON ERROR) FROM profiles;
SELECT JSON_VALUE(doc, $1) FROM profiles;
SELECT doc + 1 FROM profiles;
