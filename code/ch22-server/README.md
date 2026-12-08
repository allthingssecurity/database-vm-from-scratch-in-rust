# Chapter 22: Server mode

platodb learns to speak PostgreSQL's wire protocol, version 3. `platodb serve FILE` serves one database file on
127.0.0.1:5433, and PostgreSQL's own clients connect to it: psql, pgbench and a driver (psycopg 3). Sessions keep a
transaction open across round trips (`BEGIN` ... `COMMIT`), two sessions show snapshot isolation and a write
conflict, pgbench builds its tables and runs its TPC-B-like script in its three query modes, and the server is
killed while pgbench runs without losing a commit pgbench was told about. The file then opens in the shell.

What changed in platodb:

- **`platodb-server`** (new crate): the protocol. `wire.rs` (framing, the startup packet), `session.rs` (startup,
  the simple and extended protocols, transaction status, errors and notices), `values.rs` (type OIDs, values in
  PostgreSQL's text and binary forms), `catalog.rs` (the catalog queries of psql's `\dt`, `\di` and `\d TABLE`).
  The standard library's sockets and threads, no other dependency. Spec 13.7.
- **`platodb-cli/src/serve.rs`**: `platodb serve FILE [--listen ADDR] [--busy-timeout MS] [--max-connections N]`.
  `PLATODB_TRACE=wire` prints the messages a client sends and the server's CommandComplete and ErrorResponse;
  `PLATODB_TRACE=sessions` a line per session, with its WAL's commits and syncs when it closes.
- **`platodb/src/lib.rs`**: transaction blocks (`BEGIN`, `COMMIT`, `ROLLBACK`, a failed block's 25P02), the catalog
  digest that recompiles a statement after another connection's schema change, `TRUNCATE`, `ALTER TABLE ... ADD
  PRIMARY KEY`, `wal_stats()`. Spec 12.7, 13.3.
- **`platodb-sql`**: tables without a primary key (a hidden `rowid`), `generate_series(a, b)`, `DROP ... IF EXISTS`
  with several names, `char(n)` and `varchar(n)`, `WITH (fillfactor = n)`, `CURRENT_TIMESTAMP`. Spec 5.2, 13.4.9.
- **`platodb-store`**: group commit (`group.rs`; the WAL is synced after the writer lock is released, one sync for
  every commit written before it), and a release of the writer lock wakes the process's waiting connections. Spec
  12.4, 12.5.
- **`conformance/sql/blocks.sql`** and **`pgbench.sql`**: the new SQL; `create.sql`'s case of a table without a
  primary key now expects success, and a column named `rowid` is its new error case (42701).

Files here:

- `questions.sql`: chapter 21's questions, asked through psql and of the file.
- `python/prepared.py` (a statement prepared on the server, binary results, a transaction) and
  `python/isolation.py` (two interleaved sessions; with `repeatable-read`, the same script for PostgreSQL).
- `tpcb.py`: pgbench's TPC-B-like transactions as SQL text, for one client with no server (the platodb shell and
  SQLite's `sqlite3`).
- `latency.py`: latency percentiles from pgbench's `-l` logs.
- `insert.sql`: a pgbench script of one `INSERT` per transaction, for group commit's counts.
- `build.sh`/`build.ps1` (the workspace's tests), `run.sh`/`run.ps1` (the chapter's story), `timing.sh` (the
  timings, for the Linux lab VM only).

**Machine:** your own Linux or macOS machine, with Rust 1.100.1 (`code/platodb/rust-toolchain.toml`), PostgreSQL
19's client programs `psql` and `pgbench` (no PostgreSQL server is needed), and Python 3 with psycopg 3. The `.ps1`
forms are for Windows, where nothing of this chapter has run yet. No timings on a laptop: `run.sh` prints counts and
checks only.

## Run it

On Ubuntu or Debian, Python's `venv` module is a package of its own: `sudo apt install python3-venv` first.

```
$ python3 -m venv venv && venv/bin/pip install "psycopg[binary]==3.3.9"
$ ./build.sh                       # tests (Windows: .\build.ps1)
$ PYTHON=venv/bin/python ./run.sh  # the story (Windows: .\run.ps1)
```

`PSQL=...` and `PGBENCH=...` name psql and pgbench (on the PATH by default), `PYTHON=...` a Python with psycopg,
`PORT=N` the server's port (5433), `WORK=DIR` the folder for the files (`work/` here), `SQLITE3=...` the sqlite3
shell, which adds the single-client comparison with SQLite at the end.

What you should see from `run.sh`, in order: the client versions; the server's first line (`platodb 0.1.0 serving
social.db on 127.0.0.1:5433 (PostgreSQL protocol 3; trust: no password)`); the answers to `questions.sql` and "psql
and the shell: the same bytes", with the messages psql sent for one question; `\dt` and `\d users`; psycopg's
prepared statement, its binary results and its transaction, with the messages it sent (`Parse "_pg3_0"` once, then
`Bind` and `Execute`); the two sessions, ending in SQLSTATE 40001; pgbench's tables and three runs of 1,000
transactions, each with 0 failed, its sessions' commits and syncs, and the four sums agreeing ("distinct sums ...:
1"); 1,000 one-row inserts from 8 clients (`insert.sql`), most of them made durable by another session's sync;
`platodb check` ok; three crash rounds, then "every transaction pgbench was told had committed is in the file",
the sums agreeing again, and the file in the shell. Counts that depend on timing (how many transactions a round
logged, how many syncs a run made) change from run to run; the checks do not.

## More commands

The server by hand, and psql against it:

```
../platodb/target/release/platodb serve work/social.db
psql -h 127.0.0.1 -p 5433 -U me social
```

The user name and database name are not checked: there is one file and no password. To listen on another address,
`--listen 0.0.0.0:5433`; the server then warns that anyone who reaches the port can read and change the file.

The wire trace of one pgbench transaction in prepared mode:

```
PLATODB_TRACE=wire ../platodb/target/release/platodb serve work/social.db 2> wire.txt &
pgbench -h 127.0.0.1 -p 5433 -n -M prepared -c 1 -t 1 social; kill %1; grep -v '^s1: ' wire.txt
```

The isolation script against PostgreSQL 19 (any cluster you have; `repeatable-read` asks for that level):

```
venv/bin/python python/isolation.py "host=127.0.0.1 port=5432 user=postgres dbname=postgres"
venv/bin/python python/isolation.py "host=127.0.0.1 port=5432 user=postgres dbname=postgres" repeatable-read
```

It makes its own table, `acct`, dropping any table of that name first.

## Timings (Linux lab VM)

`timing.sh` runs pgbench (`-M prepared`, 1, 4 and 16 clients, 60 s each) against `platodb serve` and against
PostgreSQL 19 on the same Local SSD, and prints TPS, failed transactions and p50/p95/p99 latency (from `-l` logs,
`latency.py`); then 10,000 transactions of `tpcb.py` by one client in the platodb shell and in `sqlite3` (WAL,
`synchronous=FULL`). `PGDATA_PORT` names the PostgreSQL cluster's port, `WORK` a folder on the Local SSD.

## Tests that read other chapters' folders

- None of this chapter's scripts read another chapter's folder. `questions.sql` is a copy of
  `../ch21-cli/questions.sql` (plus a comment); the social example is chapter 18's
  (`code/platodb/platodb/examples/social.rs`).
