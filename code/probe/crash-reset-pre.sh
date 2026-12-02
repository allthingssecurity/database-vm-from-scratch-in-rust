#!/bin/sh
# Before a hard reset: a marker file on the local SSD (synced), and pgbench
# running against the local-SSD cluster when the VM is reset.
echo "marker $(date -u +%T)" | sudo tee /mnt/nvme/marker >/dev/null; sync
sudo -u postgres psql -p 5433 -qAt -c "select 'history rows before ' || count(*) from pgbench_history" bench
sudo -u postgres nohup pgbench -p 5433 -c 4 -j 2 -T 120 bench >/dev/null 2>&1 &
sleep 1; echo "pgbench running"
