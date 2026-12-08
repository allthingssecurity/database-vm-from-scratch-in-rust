-- Six questions of social.db, chapter 21's questions.sql (and chapter
-- 20's queries.sql): psql asks them through the server, the shell asks
-- them of the file, and the answers must be the same bytes.
SELECT count(*), min(joined), max(joined) FROM users;
SELECT id, name, city FROM users WHERE id = 4242;
SELECT count(*), max(at) FROM posts WHERE author = 4242;
SELECT g.who FROM GRAPH_TABLE (social MATCH (a)-[IS follows]->(b) COLUMNS (a.id AS me, b.id AS who)) g WHERE g.me = 4242 ORDER BY g.who;
SELECT JSON_VALUE(doc, '$.bio') FROM profiles WHERE id = 4242;
SELECT u.id, u.name, JSON_VALUE(p.doc, '$.bio') AS bio, max(po.at) AS last_post FROM users me, GRAPH_TABLE (social MATCH (a)-[IS follows]->(f)-[IS follows]->(x) COLUMNS (a.id AS me, x.id AS who)) g, users u, posts po, profiles p WHERE me.id = 4242 AND g.me = me.id AND u.id = g.who AND u.city = me.city AND u.id <> me.id AND po.author = u.id AND po.at >= '2026-12-07 00:00:00' AND p.id = u.id GROUP BY u.id, u.name, JSON_VALUE(p.doc, '$.bio') ORDER BY last_post DESC;
