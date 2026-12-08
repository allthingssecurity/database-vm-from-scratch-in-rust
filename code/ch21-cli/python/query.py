"""query.py (chapter 21): SQL statements from standard input, one a line,
asked of a platodb database from Python, through the binding platodb.py.
Rows are printed as the shell's list mode prints them, so the output can
be compared with the shell's and query.c's.

    python3 query.py social.db < questions.sql
"""
import sys

import platodb


def text(v):
    """A value as the shell's list mode prints it."""
    if v is None:
        return ""
    if isinstance(v, bool):
        return "true" if v else "false"
    if isinstance(v, float):
        return repr(v)
    return str(v)  # datetime prints as 2026-12-07 10:00:00


try:
    db = platodb.connect(sys.argv[1])
except platodb.Error as e:
    sys.exit(f"{sys.argv[1]}: {e}")
failed = 0
with db:
    for line in sys.stdin:
        line = line.strip()
        if not line or line.startswith("--"):
            continue
        try:
            for row in db.execute(line):
                print("|".join(text(v) for v in row))
        except platodb.Error as e:
            print(e, file=sys.stderr)
            failed += 1
sys.exit(1 if failed else 0)
