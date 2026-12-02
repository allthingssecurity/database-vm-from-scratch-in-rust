#!/bin/sh
# After the reset: is the local SSD's file system still there, and does the
# PostgreSQL cluster on it recover?
uptime; ls /dev/nvme0n1 && sudo mount /dev/nvme0n1 /mnt/nvme && cat /mnt/nvme/marker
sudo dmesg | grep -i -E "EXT4-fs \(nvme0n1\)" | cut -c1-140
pg_lsclusters
sudo pg_ctlcluster 18 nvme start 2>&1 | tail -2; sleep 2; pg_lsclusters
sudo grep -E "interrupted|redo|ready to accept" /var/log/postgresql/postgresql-18-nvme.log | tail -4 | cut -c1-160
sudo -u postgres psql -p 5433 -qAt -c "select 'history rows after ' || count(*) from pgbench_history" bench
