#!/bin/sh
# Chapter 2, on a lab VM made by ssd-vm.sh and setup-vm.sh: what got
# installed, which disk is the local SSD, and what one fdatasync costs on
# it (the probe's WAL-like fio pattern, 10,240 writes, twice).
set -e
echo "== versions"
rustc --version; cargo --version; wasmtime --version
psql --version
sudo -u postgres psql -Atc 'select version()'
pg_lsclusters
sqlite3 --version
sqlite3 :memory: 'select sqlite_version()'
echo "== disks"
lsblk -d -o NAME,SIZE,MODEL
findmnt /mnt/ssd
D=$(basename "$(readlink -f /dev/disk/by-id/google-local-nvme-ssd-0)")
echo "$D write_cache: $(cat /sys/block/"$D"/queue/write_cache)," \
  "fua: $(cat /sys/block/"$D"/queue/fua)"
# ext4 journal commits so far (first number of the jbd2 info file).
J=$(ls -d /proc/fs/jbd2/"$D"-*)
commits() { awk 'NR == 1 { print $1 }' "$J/info"; }
# 4 KiB blocks in extents that filefrag flags unwritten (column 6: length).
unwritten() {
  filefrag -v "$1" | awk '/unwritten/ { n += $6 } END { print n + 0 }'
}
# 10,240 writes of 8 KiB with an fdatasync after each, twice over the same
# 80 MiB file. fallocate reserves its blocks without writing them, as a
# database does when it grows a file ahead of time: ext4 marks the extents
# unwritten (filefrag shows them) until data lands in them.
F=/mnt/ssd/wal.test
fallocate -l 80MiB $F
for pass in "fallocated file" "same file again"; do
  echo "== 8 KiB writes, fdatasync after each, on /mnt/ssd: $pass"
  sync
  echo "blocks still unwritten: $(unwritten $F)"
  c0=$(commits)
  fio --name=wal --filename=$F --rw=write --bs=8k --size=80m \
    --ioengine=psync --fdatasync=1 --percentile_list=50:99 |
    grep -E 'IOPS|clat \(|sync \(|50th'
  echo "ext4 journal commits: $(( $(commits) - c0 ))"
done
rm -f $F
