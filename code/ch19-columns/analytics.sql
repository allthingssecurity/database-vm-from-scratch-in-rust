-- Chapter 19: four questions about many posts, one about one post.
-- run.sh runs each line, first on the rows, then on the column copy.
SELECT count(*), min(at), max(at) FROM posts WHERE text = 'match today'
SELECT count(*), sum(author) FROM posts WHERE at >= TIMESTAMP '2026-12-07 00:00:00'
SELECT count(*), max(at) FROM posts WHERE author >= 90000
SELECT text, count(*) FROM posts WHERE at >= TIMESTAMP '2026-12-07 00:00:00' GROUP BY text ORDER BY count(*) DESC, text LIMIT 3
SELECT * FROM posts WHERE id = 1234
