-- Pages, cells, fill and depth of each b-tree in a SQLite file, from the
-- dbstat virtual table (SQLite built with SQLITE_ENABLE_DBSTAT_VTAB).
-- fill = bytes in use / bytes of the pages, as platodb debug tree counts.
.headers on
.mode column
SELECT name, pagetype AS type, count(*) AS pages, sum(ncell) AS cells,
       round(100.0 * sum(pgsize - unused) / sum(pgsize), 1) AS fill,
       max(length(path) - length(replace(path, '/', ''))) AS depth
FROM dbstat WHERE name <> 'sqlite_schema'
GROUP BY name, pagetype ORDER BY name, depth;
SELECT (SELECT page_count FROM pragma_page_count) AS file_pages,
       (SELECT freelist_count FROM pragma_freelist_count) AS free_pages;
