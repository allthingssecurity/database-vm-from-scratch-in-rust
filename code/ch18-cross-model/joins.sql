SELECT u.id, u.name, JSON_VALUE(p.doc, '$.bio') AS bio,
  max(po.at) AS last_post
FROM users me, follows f1, follows f2, users u, posts po, profiles p
WHERE me.id = 4242 AND f1.src = me.id AND f2.src = f1.dst
  AND u.id = f2.dst AND u.city = me.city AND u.id <> me.id
  AND po.author = u.id AND po.at >= '2026-12-07 00:00:00'
  AND p.id = u.id
GROUP BY u.id, u.name, JSON_VALUE(p.doc, '$.bio')
ORDER BY last_post DESC
