#!/usr/bin/env bash
# Chapter 8, Linux only: what one durable 8 KiB write costs, five ways,
# on a file whose blocks were all written before (so ext4 has no metadata
# to commit): write + fdatasync, write + fsync, O_DSYNC writes, and the
# same with O_DIRECT. fio does the writes; perf counts the requests the
# block layer sends the disk (block:block_rq_issue), by their flags:
# W a write, FF a cache flush, WF a write with FUA (Force Unit Access).
# Needs root for perf. WORK: a folder on the disk to measure.
set -e
HERE=$(cd "$(dirname "$0")" && pwd)
N=${N:-10000}
WORK=${WORK:-$HERE/work}
mkdir -p "$WORK/fsync"
cd "$WORK/fsync"
DEV=$(basename "$(findmnt -no SOURCE --target .)")
MAJMIN=$(lsblk -dno MAJ:MIN "/dev/$DEV" | tr -d ' ' | tr : ,)
JBD=$(ls -d /proc/fs/jbd2/"$DEV"-*)/info
echo "disk $DEV ($MAJMIN): write cache $(cat /sys/block/"$DEV"/queue/write_cache), fua $(cat /sys/block/"$DEV"/queue/fua)"
# Every block written for real, then synced: no unwritten extents.
dd if=/dev/zero of=f bs=1M count=80 conv=fsync status=none
run() {
  name=$1; shift
  j0=$(awk 'NR == 1 { print $1 }' "$JBD")
  sudo perf record -q -e block:block_rq_issue -a -o perf.data -- \
    fio --name=w --filename=f --size=80M --bs=8k --rw=write --number_ios="$N" \
      --ioengine=psync --output-format=json "$@" > fio.json 2>/dev/null
  j1=$(awk 'NR == 1 { print $1 }' "$JBD")
  sudo perf script -i perf.data 2>/dev/null |
    awk -v d="$MAJMIN" '{ for (i = 1; i < NF; i++) if ($i == d) print $(i + 1) }' |
    sed 's/S//g; s/M//g' | sort | uniq -c | awk '{ printf "%s %s, ", $1, $2 }' > rq.txt
  python3 - "$name" "$((j1 - j0))" "$(cat rq.txt)" <<'PY'
import json, sys
name, journal, rq = sys.argv[1], sys.argv[2], sys.argv[3]
w = json.load(open("fio.json"))["jobs"][0]["write"]
clat = w["clat_ns"]["percentile"]["50.000000"] / 1000
sync = json.load(open("fio.json"))["jobs"][0].get("sync", {})
s = sync.get("lat_ns", {}).get("percentile", {}).get("50.000000", 0) / 1000
print(f"{name:<24} {w['iops']:>8.0f} writes/s  median write {clat:>5.0f} us"
      f"  sync {s:>5.0f} us  journal commits {journal}")
print(f"{'':<24} requests: {rq.rstrip(', ')}")
PY
}
run "write + fdatasync" --fdatasync=1
run "write + fsync" --fsync=1
run "O_DSYNC" --sync=dsync
run "O_DIRECT + fdatasync" --direct=1 --fdatasync=1
run "O_DIRECT|O_DSYNC" --direct=1 --sync=dsync
