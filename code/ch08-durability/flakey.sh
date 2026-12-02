#!/usr/bin/env bash
# Chapter 8, Linux only: the disk stops writing at a random moment.
# dm-flakey with drop_writes acknowledges every write and keeps none, as a
# disk does that loses power while the computer goes on for a moment.
# Each round: the writer commits on ext4 over dm-flakey; after a random
# 20 to 400 ms the table is switched to drop_writes; the writer is killed
# a moment later; the file system is unmounted, the disk switched back,
# mounted again (ext4 replays its journal), and `platodb debug verify`
# must find every commit the writer had reported before the switch.
# Needs root. PLATODB_SYNC=off runs the writer without syncs.
set -e
HERE=$(cd "$(dirname "$0")" && pwd)
ROUNDS=${ROUNDS:-50}
SEED=${SEED:-1}
SYNC=${PLATODB_SYNC:-full}
(cd "$HERE/../platodb" && cargo build -q --locked --release -p platodb-cli)
P="$HERE/../platodb/target/release/platodb"
W="${WORK:-$HERE/work}/flakey-$SYNC"
sudo rm -rf "$W"
mkdir -p "$W"
cd "$W"
sudo modprobe dm-flakey
truncate -s 1G disk.img
MNT=/mnt/fl
sudo mkdir -p $MNT
cleanup() {
  mountpoint -q $MNT && sudo umount $MNT
  [ -e /dev/mapper/pl-fl ] && sudo dmsetup remove pl-fl
  sudo losetup -j "$W/disk.img" -O NAME -n | xargs -r sudo losetup -d
}
trap cleanup EXIT
DEV=$(sudo losetup -f --show --direct-io=on disk.img)
SZ=$(sudo blockdev --getsz "$DEV")
UP="0 $SZ flakey $DEV 0 86400 0"
DROP="0 $SZ flakey $DEV 0 0 86400 1 drop_writes"
# --nolockfs: suspending must not freeze ext4, which would write out the
# page cache first and hide exactly the writes a power cut loses.
table() {
  sudo dmsetup suspend --nolockfs pl-fl
  sudo dmsetup load pl-fl --table "$1"
  sudo dmsetup resume pl-fl
}
sudo dmsetup create pl-fl --table "$UP"
sudo mkfs.ext4 -q -E nodiscard,lazy_itable_init=0,lazy_journal_init=0 \
  /dev/mapper/pl-fl
sudo mount /dev/mapper/pl-fl $MNT
sudo chown "$(id -u):$(id -g)" $MNT
"$P" init $MNT/p.db >/dev/null
sync # the empty file system and database are on the disk before any cut
RANDOM=$SEED
next=1
: > rounds.txt
echo "== $ROUNDS power cuts, sync mode $SYNC"
for r in $(seq "$ROUNDS"); do
  PLATODB_SYNC=$SYNC "$P" debug writer $MNT/p.db seed="$SEED" from="$next" \
    > w.out 2>/dev/null &
  wpid=$!
  ms=$((20 + RANDOM % 380))
  sleep "$(awk -v m="$ms" 'BEGIN { print m / 1000 }')"
  # Every commit printed by now returned before the disk stopped; the
  # writer goes on committing until the switch, so the disk may hold
  # more than this.
  lo=$(sed -n 's/^commit //p' w.out | tail -1)
  lo=${lo:-$((next - 1))}
  table "$DROP"
  sleep 0.2
  kill -9 $wpid
  wait $wpid 2>/dev/null || true
  sudo umount $MNT
  table "$UP"
  sudo mount /dev/mapper/pl-fl $MNT
  if out=$("$P" debug verify $MNT/p.db seed="$SEED" min="$lo" 2>&1); then
    t=$(echo "$out" | sed -n 's/.*: transaction \([0-9]*\),.*/\1/p')
    echo "$r $ms ms: reported $lo, on disk $t, ok" >> rounds.txt
  else
    t=$(echo "$out" | sed -n 's/.*transaction \([0-9]*\) on disk.*/\1/p')
    echo "$r $ms ms: reported $lo, FAIL $(echo "$out" | tail -1)" >> rounds.txt
    if [ -z "$t" ]; then
      # Not a sound file: start over with a new one.
      rm -f $MNT/p.db $MNT/p.db-wal
      "$P" init $MNT/p.db >/dev/null
      sync
      t=0
    fi
  fi
  next=$((t + 1))
done
head -5 rounds.txt
echo "..."
echo "== results"
echo "rounds: $ROUNDS, last commit reported: $(tail -1 rounds.txt | cut -d' ' -f5 | tr -d ,)"
echo "  ok, every reported commit on disk, contents equal to the model: $(grep -c ', ok$' rounds.txt)"
echo "  failed: $(grep -c FAIL rounds.txt)"
grep FAIL rounds.txt | head -3 || true
