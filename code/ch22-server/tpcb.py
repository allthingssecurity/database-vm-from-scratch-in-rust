"""Chapter 22: a TPC-B-like run as SQL text, for one client of an
embedded database (SQLite's sqlite3 shell, or `platodb shell`), where
pgbench cannot go: there is no server to connect to.

`tpcb.py init SCALE` prints the four tables of pgbench's scale SCALE
(SCALE branches, 10 tellers and 100,000 accounts per branch) and their
rows, in one transaction. `tpcb.py run N SEED` prints N transactions of
pgbench's default script, with its random choices drawn from SEED: the
same text for both databases, so the same final balances.
"""
import random
import sys


def init(scale):
    print("CREATE TABLE pgbench_branches (bid int PRIMARY KEY, bbalance int, filler text);")
    print("CREATE TABLE pgbench_tellers (tid int PRIMARY KEY, bid int, tbalance int, filler text);")
    print("CREATE TABLE pgbench_accounts (aid int PRIMARY KEY, bid int, abalance int, filler text);")
    print("CREATE TABLE pgbench_history (tid int, bid int, aid int, delta int, mtime timestamp, filler text);")
    print("BEGIN;")
    for b in range(1, scale + 1):
        print(f"INSERT INTO pgbench_branches (bid, bbalance) VALUES ({b}, 0);")
    for t in range(1, 10 * scale + 1):
        print(f"INSERT INTO pgbench_tellers (tid, bid, tbalance) VALUES ({t}, {(t - 1) // 10 + 1}, 0);")
    for a in range(1, 100000 * scale + 1):
        print(f"INSERT INTO pgbench_accounts (aid, bid, abalance, filler) VALUES ({a}, {(a - 1) // 100000 + 1}, 0, '');")
    print("COMMIT;")


def run(n, seed, scale=1):
    r = random.Random(seed)
    for _ in range(n):
        aid = r.randint(1, 100000 * scale)
        bid = r.randint(1, scale)
        tid = r.randint(1, 10 * scale)
        delta = r.randint(-5000, 5000)
        print("BEGIN;")
        print(f"UPDATE pgbench_accounts SET abalance = abalance + {delta} WHERE aid = {aid};")
        print(f"SELECT abalance FROM pgbench_accounts WHERE aid = {aid};")
        print(f"UPDATE pgbench_tellers SET tbalance = tbalance + {delta} WHERE tid = {tid};")
        print(f"UPDATE pgbench_branches SET bbalance = bbalance + {delta} WHERE bid = {bid};")
        print("INSERT INTO pgbench_history (tid, bid, aid, delta, mtime) "
              f"VALUES ({tid}, {bid}, {aid}, {delta}, CURRENT_TIMESTAMP);")
        print("END;")


if __name__ == "__main__":
    if sys.argv[1:2] == ["init"]:
        init(int(sys.argv[2]))
    elif sys.argv[1:2] == ["run"]:
        run(int(sys.argv[2]), int(sys.argv[3]))
    else:
        sys.exit("usage: tpcb.py init SCALE | tpcb.py run N SEED")
