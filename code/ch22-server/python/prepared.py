"""Chapter 22: a PostgreSQL driver (psycopg 3) on platodb's server.

One statement prepared on the server (Parse once, then Bind and Execute
for each argument), arguments and results in text and in binary, and a
transaction across round trips. Usage: prepared.py DSN
"""
import datetime
import sys

import psycopg

dsn = sys.argv[1]
with psycopg.connect(dsn) as conn:
    print("server_version", conn.info.parameter_status("server_version"))
    cur = conn.cursor()
    # prepare=True: psycopg sends Parse for a named statement (_pg3_0)
    # now, and only Bind/Execute each time after.
    for uid in (4242, 17, 99999):
        cur.execute(
            "SELECT id, name, city FROM users WHERE id = %s", (uid,), prepare=True
        )
        print(uid, "->", cur.fetchall())
    # Binary results: psycopg asks for them in Bind and decodes them.
    cur = conn.cursor(binary=True)
    cur.execute(
        "SELECT count(*), min(joined), max(joined) FROM users WHERE city = %s",
        ("Lisbon",),
    )
    n, first, last = cur.fetchone()
    print("binary:", n, first.isoformat(), last.isoformat())
    # A timestamp and a float as arguments, an INSERT, then the commit:
    # psycopg's connection is not in autocommit, so it sent BEGIN first.
    cur.execute(
        "INSERT INTO posts (id, author, at, text) VALUES (%s, %s, %s, %s)",
        (900022, 4242, datetime.datetime(2026, 12, 7, 12, 0, 0), "via psycopg"),
    )
    print("insert rowcount", cur.rowcount, "status", conn.info.transaction_status.name)
    conn.commit()
    print("after commit", conn.info.transaction_status.name)
    cur.execute("SELECT text, at FROM posts WHERE id = %s", (900022,))
    print(cur.fetchone())
    conn.rollback()
