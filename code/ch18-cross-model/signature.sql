SELECT u.id, u.name, JSON_VALUE(p.doc, '$.bio') AS bio,
  max(po.at) AS last_post
FROM users me,
  GRAPH_TABLE (social
    MATCH (a)-[IS follows]->(f)-[IS follows]->(x)
    COLUMNS (a.id AS me, x.id AS who)) g,
  users u, posts po, profiles p
WHERE me.id = 4242 AND g.me = me.id
  AND u.id = g.who AND u.city = me.city AND u.id <> me.id
  AND po.author = u.id AND po.at >= '2026-12-07 00:00:00'
  AND p.id = u.id
GROUP BY u.id, u.name, JSON_VALUE(p.doc, '$.bio')
ORDER BY last_post DESC
