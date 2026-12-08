-- Chapter 22: transaction blocks (spec 12.7), as a server's session runs
-- them. BEGIN holds every statement's commit until COMMIT; ROLLBACK
-- drops what the block wrote; an error ends the block, which then takes
-- only COMMIT (answered ROLLBACK) or ROLLBACK.
CREATE TABLE acct (id int PRIMARY KEY, bal int NOT NULL);
INSERT INTO acct VALUES (1, 100), (2, 100);
BEGIN;
UPDATE acct SET bal = bal - 10 WHERE id = 1;
UPDATE acct SET bal = bal + 10 WHERE id = 2;
SELECT id, bal FROM acct ORDER BY id;
COMMIT;
SELECT id, bal FROM acct ORDER BY id;
BEGIN TRANSACTION ISOLATION LEVEL REPEATABLE READ;
DELETE FROM acct WHERE id = 2;
INSERT INTO acct VALUES (3, 5);
ROLLBACK;
SELECT id, bal FROM acct ORDER BY id;
START TRANSACTION;
INSERT INTO acct VALUES (4, 1);
INSERT INTO acct VALUES (1, 1);
SELECT count(*) FROM acct;
COMMIT;
SELECT id, bal FROM acct ORDER BY id;
BEGIN;
BEGIN;
SELECT x FROM nowhere;
ROLLBACK;
COMMIT;
ROLLBACK;
END;
-- DDL in a block is part of it.
BEGIN WORK;
CREATE TABLE gone (a int PRIMARY KEY);
INSERT INTO gone VALUES (1);
ABORT;
SELECT * FROM gone;
