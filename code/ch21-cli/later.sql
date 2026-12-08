-- What the other doors wrote (chapter 21): Ada's sign-up from Python (a
-- row, a document, an edge), a post from C, and, after the browser, the
-- city it gave Ada.
SELECT u.id, u.name, u.city, JSON_VALUE(p.doc, '$.bio') FROM users u, profiles p WHERE u.id > 100000 AND p.id = u.id ORDER BY u.id;
SELECT g.who FROM GRAPH_TABLE (social MATCH (a)-[IS follows]->(b) COLUMNS (a.id AS me, b.id AS who)) g WHERE g.me = 100002;
SELECT id, author, at, text FROM posts WHERE id > 900000 ORDER BY id;
