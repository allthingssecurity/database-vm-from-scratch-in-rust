"""Chapter 22: two sessions, interleaved, on one platodb server.

Session A opens a transaction and reads; session B changes the row and
commits; A reads again (its snapshot: the old value), then writes the
same row: a write conflict, SQLSTATE 40001. Then A holds the writer lock
in a transaction while B tries to write: B waits until A commits. Last,
A writes a row after B committed a change to another row. With a second
argument, `repeatable-read`, A's transactions ask for that level (for
the same script on PostgreSQL, whose default is READ COMMITTED).
Usage: isolation.py DSN [repeatable-read]
"""
import sys
import threading

import psycopg

dsn = sys.argv[1]
a = psycopg.connect(dsn)  # psycopg sends BEGIN before A's first statement
if sys.argv[2:] == ["repeatable-read"]:
    a.isolation_level = psycopg.IsolationLevel.REPEATABLE_READ
b = psycopg.connect(dsn, autocommit=True)  # each statement commits alone
b.execute("DROP TABLE IF EXISTS acct")
b.execute("CREATE TABLE acct (id int PRIMARY KEY, bal int)")
b.execute("INSERT INTO acct VALUES (1, 100), (2, 100)")


def show(who, sql, conn):
    print(f"{who}: {sql} -> {conn.execute(sql).fetchall()}")


print("-- snapshot isolation and a write conflict")
show("A", "SELECT bal FROM acct WHERE id = 1", a)
b.execute("UPDATE acct SET bal = bal + 5 WHERE id = 1")
print("B: UPDATE acct SET bal = bal + 5 WHERE id = 1 -> committed")
show("A", "SELECT bal FROM acct WHERE id = 1", a)
show("B", "SELECT bal FROM acct WHERE id = 1", b)
try:
    cur = a.execute("UPDATE acct SET bal = bal - 10 WHERE id = 1")
    print(f"A: UPDATE acct SET bal = bal - 10 WHERE id = 1 -> {cur.statusmessage}")
    a.commit()
except psycopg.Error as e:
    print(f"A: UPDATE acct SET bal = bal - 10 WHERE id = 1 -> {e.sqlstate}: {e}")
    print("A: transaction status", a.info.transaction_status.name)
    a.rollback()
    print("A: ROLLBACK; status", a.info.transaction_status.name)

print("-- one writer: B waits for A's COMMIT")
events = []
a.execute("UPDATE acct SET bal = bal - 10 WHERE id = 1")
events.append("A: UPDATE id 1, transaction still open")


def writer_b():
    events.append("B: UPDATE id 2 sent")
    b.execute("UPDATE acct SET bal = bal + 10 WHERE id = 2")
    events.append("B: UPDATE id 2 done")


t = threading.Thread(target=writer_b)
t.start()
t.join(timeout=0.5)
events.append(f"B still waiting after A's UPDATE: {t.is_alive()}")
a.commit()
events.append("A: COMMIT")
t.join()
for e in events:
    print(e)
show("B", "SELECT id, bal FROM acct ORDER BY id", b)

print("-- A writes row 1 after B committed a change to row 2")
show("A", "SELECT bal FROM acct WHERE id = 1", a)
b.execute("UPDATE acct SET bal = bal + 1 WHERE id = 2")
print("B: UPDATE acct SET bal = bal + 1 WHERE id = 2 -> committed")
try:
    cur = a.execute("UPDATE acct SET bal = bal + 1 WHERE id = 1")
    print(f"A: UPDATE acct SET bal = bal + 1 WHERE id = 1 -> {cur.statusmessage}")
    a.commit()
except psycopg.Error as e:
    print(f"A: UPDATE acct SET bal = bal + 1 WHERE id = 1 -> {e.sqlstate}: {e}")
    a.rollback()
show("B", "SELECT id, bal FROM acct ORDER BY id", b)
a.close()
b.close()
