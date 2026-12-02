#!/bin/sh
# kill -9 the PostgreSQL server (local-SSD cluster) in the middle of pgbench,
# restart it and show that crash recovery replayed the WAL.
P="sudo -u postgres"; D=/mnt/nvme/pg/18
$P pgbench -p 5433 -c 4 -j 2 -T 30 bench >/tmp/pgb.out 2>&1 &
sleep 8
PID=$(sudo head -1 $D/postmaster.pid)
echo "kill -9 postmaster $PID at $(date -u +%T)"; sudo kill -9 $PID
sudo pkill -9 -u postgres -f "postgres: 18/nvme" ; sleep 2; wait
tail -3 /tmp/pgb.out
sudo pg_ctlcluster 18 nvme start 2>&1 | tail -2; sleep 2
sudo grep -E "interrupted|redo|ready to accept|checkpoint complete" /var/log/postgresql/postgresql-18-nvme.log | tail -5 | cut -c1-160
$P psql -p 5433 -qAt -c "select 'accounts ' || count(*) from pgbench_accounts" -c "select 'history rows ' || count(*) from pgbench_history" bench
