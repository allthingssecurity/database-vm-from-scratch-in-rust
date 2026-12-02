#!/usr/bin/env bash
# Chapter 8, Linux only: a power cut, recorded and replayed. dm-log-writes
# sits between ext4 and a disk and logs every block write in the order
# the disk acknowledged it, with its FLUSH and FUA flags. The platodb
# writer commits COMMITS transactions on that file system; after each
# commit returns, the script writes a mark ("cN") into the log. Then the
# log is replayed onto a scratch disk up to many points (every FLUSH, every
# FUA write, every mark and RANDOM_POINTS entries in between, where some
# writes after the last flush are on the disk and others are not), and
# at each point a snapshot of the scratch disk is mounted (ext4 replays
# its journal) and `platodb check` and `platodb debug verify` must find
# a sound file holding transaction N or N+1, where cN is the last mark.
#
# Needs root (dmsetup, losetup, mount) and replay-log from xfstests
# (get-replay-log.sh). PLATODB_SYNC=off runs the writer without syncs:
# the replay must then find lost commits. WORK: a folder on a fast disk.
set -e
HERE=$(cd "$(dirname "$0")" && pwd)
COMMITS=${COMMITS:-300}
RANDOM_POINTS=${RANDOM_POINTS:-300}
SEED=${SEED:-1}
SYNC=${PLATODB_SYNC:-full}
RL=${REPLAY_LOG:-$HOME/xfstests/src/log-writes/replay-log}
(cd "$HERE/../platodb" && cargo build -q --locked --release -p platodb-cli)
P="$HERE/../platodb/target/release/platodb"
W="${WORK:-$HERE/work}/powerloss-$SYNC"
sudo rm -rf "$W"
mkdir -p "$W"
cd "$W"
sudo modprobe dm-log-writes
sudo modprobe dm-snapshot
truncate -s 1G data.img replay.img
truncate -s 8G log.img
truncate -s 256M cow.img
MNT=/mnt/pl CHK=/mnt/plcheck
sudo mkdir -p $MNT $CHK
cleanup() {
  mountpoint -q $CHK && sudo umount $CHK
  mountpoint -q $MNT && sudo umount $MNT
  for d in pl-snap pl-log; do
    [ -e /dev/mapper/$d ] && sudo dmsetup remove $d
  done
  for f in data log replay cow; do
    sudo losetup -j "$W/$f.img" -O NAME -n | xargs -r sudo losetup -d
  done
}
trap cleanup EXIT
loop() { sudo losetup -f --show --direct-io=on "$1"; }
DATA=$(loop data.img) LOG=$(loop log.img)
REPLAY=$(loop replay.img) COW=$(loop cow.img)
SZ=$(sudo blockdev --getsz "$DATA")

echo "== record: ext4 on dm-log-writes, $COMMITS commits, sync mode $SYNC"
sudo dmsetup create pl-log --table "0 $SZ log-writes $DATA $LOG"
sudo mkfs.ext4 -q -E nodiscard,lazy_itable_init=0,lazy_journal_init=0 \
  /dev/mapper/pl-log
sudo dmsetup message pl-log 0 mark mkfs
sudo mount /dev/mapper/pl-log $MNT
sudo chown "$(id -u):$(id -g)" $MNT
PLATODB_SYNC=$SYNC "$P" init $MNT/p.db
sudo dmsetup message pl-log 0 mark init
# The writer waits for a line after each commit, so the mark lands after
# commit N returned and before transaction N+1 writes anything.
coproc WRITER {
  PLATODB_SYNC=$SYNC exec "$P" debug writer $MNT/p.db seed="$SEED" step=yes
}
while read -r line <&"${WRITER[0]}"; do
  case $line in
    commit\ *)
      n=${line#commit }
      sudo dmsetup message pl-log 0 mark "c$n"
      [ "$n" -ge "$COMMITS" ] && break
      echo go >&"${WRITER[1]}" ;;
  esac
done
eval "exec ${WRITER[1]}>&-"
wait "$WRITER_PID" || true
sudo umount $MNT
sudo dmsetup remove pl-log

echo "== the log"
sudo "$RL" --log "$LOG" --replay /dev/null --no-discard -v 2>/dev/null |
  sed -n 's/^replaying \([0-9]*\)@[0-9]*: .*flags 0x[0-9a-f]*(\(.*\))$/\1 \2/p' \
  > entries.txt
echo "entries: $(wc -l < entries.txt)"
echo "flushes: $(grep -c FLUSH entries.txt), FUA writes: $(grep -c FUA entries.txt)"
# Each mark's entry number; each search starts at the previous mark.
at=0
: > marks.txt
for m in mkfs init $(seq -f 'c%g' 1 "$n"); do
  at=$(sudo "$RL" --log "$LOG" --find --end-mark "$m" --start-entry "$at" |
       cut -d@ -f1)
  echo "$at $m" >> marks.txt
done
echo "marks: $(wc -l < marks.txt) (mkfs, init, c1 to c$n)"
first=$(head -1 marks.txt | cut -d' ' -f1)
last=$(tail -1 marks.txt | cut -d' ' -f1)
# The points: flushes, FUA writes and marks after mkfs, and random entries.
{
  awk -v f="$first" '$1 >= f && /FLUSH|FUA/ { print $1 }' entries.txt
  cut -d' ' -f1 marks.txt
  awk -v f="$first" -v l="$last" -v k="$RANDOM_POINTS" -v s="$SEED" \
    'BEGIN { srand(s); for (i = 0; i < k; i++) print f + int(rand() * (l - f)) }'
} | sort -n -u > points.txt
echo "points to replay: $(wc -l < points.txt)"

echo "== replay"
prev=-1
: > results.txt
while read -r p; do
  sudo "$RL" --log "$LOG" --replay "$REPLAY" --no-discard \
    --start-entry $((prev + 1)) --limit $((p - prev)) >/dev/null
  prev=$p
  # The last mark at or before p says what was reported by then.
  mark=$(awk -v p="$p" '$1 <= p { m = $2 } END { print m }' marks.txt)
  case $mark in
    mkfs) echo "$p $mark before-init" >> results.txt; continue ;;
    init) lo=0 ;;
    c*) lo=${mark#c} ;;
  esac
  sudo dd if=/dev/zero of="$COW" bs=4096 count=1 oflag=direct status=none
  sudo dmsetup create pl-snap --table "0 $SZ snapshot $REPLAY $COW N 8"
  if ! sudo mount /dev/mapper/pl-snap $CHK 2>/dev/null; then
    echo "$p $mark FAIL mount" >> results.txt
  elif out=$(sudo "$P" check $CHK/p.db 2>&1 &&
             sudo "$P" debug verify $CHK/p.db seed="$SEED" min="$lo" \
               max=$((lo + 1)) 2>&1); then
    t=$(echo "$out" | sed -n 's/.*: transaction \([0-9]*\),.*/\1/p')
    [ "$t" = "$lo" ] && s=reported || s=in-flight
    echo "$p $mark ok $s" >> results.txt
  else
    echo "$p $mark FAIL $(echo "$out" | tail -1)" >> results.txt
  fi
  mountpoint -q $CHK && sudo umount $CHK
  sudo dmsetup remove pl-snap
done < points.txt

echo "== results"
echo "points replayed: $(wc -l < results.txt)"
echo "  before the database was created: $(grep -c before-init results.txt)"
echo "  ok, last reported commit: $(grep -c ' ok reported' results.txt)"
echo "  ok, also the commit in flight: $(grep -c ' ok in-flight' results.txt)"
echo "  failed: $(grep -c FAIL results.txt)"
grep FAIL results.txt | sed 's/^[0-9]* c[0-9]* FAIL //; s/^[0-9]* init FAIL //' |
  sed 's/transaction [0-9]* on disk, [0-9]* reported/transaction N on disk, more reported/' |
  sort | uniq -c | sort -rn | head
grep FAIL results.txt | head -3 || true
