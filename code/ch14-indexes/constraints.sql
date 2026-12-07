-- NOT NULL, the primary key and a UNIQUE index with NULLs.
CREATE TABLE accounts (id int PRIMARY KEY, email text, name text NOT NULL);
CREATE UNIQUE INDEX accounts_email ON accounts (email);
INSERT INTO accounts VALUES (1, 'ada@example.org', 'Ada');
INSERT INTO accounts VALUES (2, 'ada@example.org', 'Twin');
INSERT INTO accounts VALUES (2, NULL, 'Nobody'), (3, NULL, 'Nemo');
INSERT INTO accounts VALUES (4, 'kay@example.org', NULL);
INSERT INTO accounts VALUES (NULL, 'x@example.org', 'X');
UPDATE accounts SET id = id + 1;
UPDATE accounts SET id = id + 10;
SELECT * FROM accounts;
