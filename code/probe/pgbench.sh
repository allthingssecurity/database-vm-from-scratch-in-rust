#!/bin/sh
# pgbench TPC-B-like, scale 10, synchronous_commit=on, on the PD cluster
# (port 5432) and the local-SSD cluster (5433).
RT=${RT:-60}
for port in 5432 5433; do
  [ $port = 5432 ] && L=pd || L=nvme
  P="sudo -u postgres"
  $P psql -p $port -qAt -c "select 'server ' || version()" | cut -c1-40
  $P psql -p $port -qAt -c "show synchronous_commit" -c "show wal_sync_method" -c "show shared_buffers" -c "show data_directory" | tr '\n' ' '; echo
  $P dropdb -p $port --if-exists bench; $P createdb -p $port bench
  $P pgbench -p $port -i -s 10 -q bench 2>&1 | tail -1
  for c in 1 8; do
    $P pgbench -p $port -c $c -j $([ $c = 1 ] && echo 1 || echo 2) -T $RT bench 2>/dev/null |
      grep -E "^(tps|latency average|number of transactions actually)" | tr '\n' ' ' | sed "s/^/$L -c $c: /"; echo
  done
done
echo "== synchronous_commit=off, -c 1, 30 s (what the fsync costs)"
for port in 5432 5433; do
  sudo -u postgres env PGOPTIONS='-c synchronous_commit=off' pgbench -p $port -c 1 -T 30 bench 2>/dev/null |
    grep -E "^(tps|latency average)" | tr '\n' ' ' | sed "s/^/port $port: /"; echo
done
