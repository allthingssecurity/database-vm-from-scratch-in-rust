#!/bin/sh
# Chapter 2: why the first minutes of a new lab VM are no time to measure.
# Makes a fresh ext4 on the local SSD (ERASES /mnt/ssd), runs the fdatasync
# check at once, watches the disk until ext4's background initialisation
# is done, then runs the same check again.
set -e
DEV=/dev/disk/by-id/google-local-nvme-ssd-0
D=$(basename "$(readlink -f $DEV)")
written() { awk '{ print $7 }' /sys/block/"$D"/stat; }   # 512-byte sectors
check() {
  fio --name=wal --filename=/mnt/ssd/wal.test --rw=write --bs=8k \
    --size=80m --ioengine=psync --fdatasync=1 --percentile_list=50:99 |
    grep -E 'IOPS|sync \(|50th' | tail -3
  rm -f /mnt/ssd/wal.test
}
sudo umount /mnt/ssd
sudo wipefs -q -a $DEV
sh ~/code/lab/inside-ssd-mount.sh >/dev/null
echo "== fresh file system, at once"
check
echo "== background writes, every 10 s"
t=0
while pgrep -x ext4lazyinit >/dev/null && [ $t -lt 600 ]; do
  s=$(written); sleep 10; t=$((t + 10))
  echo "$t s: $(( ($(written) - s) / 2048 / 10 )) MiB/s written, ext4lazyinit" \
    "$(pgrep -x ext4lazyinit >/dev/null && echo running || echo gone)"
done
echo "== the same check, now"
check
