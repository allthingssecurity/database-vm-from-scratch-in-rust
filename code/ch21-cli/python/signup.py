"""signup.py (chapter 21): chapter 18's sign-up from Python. A row, an
edge, a document and a session, built as Python values and written in one
transaction, as the Rust builder and the browser's builder write them.

    python3 signup.py social.db
"""
import datetime
import json
import sys

import platodb

token = "Py3kQ8wLm2Vx7Rt4Zc9bN1"
profile = {"handle": "ada", "bio": "Pythonist who likes chess"}
with platodb.connect(sys.argv[1]) as db:
    changes = db.transaction([
        platodb.sql("INSERT INTO users VALUES (100002, 'Ada', 'Lisbon', "
                    "'2026-12-07 00:00:00')"),
        platodb.sql("INSERT INTO follows VALUES (100002, 4242, "
                    "'2026-12-07 09:30:00')"),
        platodb.sql("INSERT INTO profiles VALUES (100002, "
                    f"'{json.dumps(profile)}')"),
        platodb.put("sessions", token, 100002,
                    datetime.datetime(2026, 12, 14)),
        platodb.put("user_sessions", 100002, token),
    ])
    print(f"committed the sign-up as one transaction: {changes} changes")
    for row in db.execute("SELECT u.name, u.city, JSON_VALUE(p.doc, "
                          "'$.bio') FROM users u, profiles p "
                          "WHERE u.id = $1 AND p.id = u.id", [100002]):
        print(row)
