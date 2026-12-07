-- The same two keyspaces as SQLite tables: WITHOUT ROWID, so each is one
-- B-tree keyed by its primary key, as a platodb keyspace is.
CREATE TABLE sessions(token TEXT PRIMARY KEY, user INT, expires INT)
  WITHOUT ROWID;
CREATE TABLE user_sessions(user INT, token TEXT, PRIMARY KEY (user, token))
  WITHOUT ROWID;
INSERT INTO sessions VALUES ('D8o3Zyf-_QXRKqdaiqACub', 38, 1796960239411054);
INSERT INTO user_sessions VALUES (38, 'D8o3Zyf-_QXRKqdaiqACub');
-- SQLite's catalog: one row per table, with its root page and its SQL.
.mode list
SELECT type, name, rootpage, sql FROM sqlite_schema;
-- get: the program, then its steps on a key that is there.
EXPLAIN SELECT user, expires FROM sessions WHERE token = ?1;
.mode list
.stats vmstep
.parameter set ?1 'D8o3Zyf-_QXRKqdaiqACub'
SELECT user, expires FROM sessions WHERE token = ?1;
.stats off
-- put, as SQLite says it
EXPLAIN INSERT OR REPLACE INTO sessions VALUES (?1, ?2, ?3);
