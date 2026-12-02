#!/bin/sh
# Storage patterns a database cares about, on one directory (a filesystem on
# the device under test). Usage: sh fio-db.sh DIR LABEL
D=${1:?usage: fio-db.sh DIR LABEL}; L=${2:-dev}
F=$D/fio.dat; RT=${RT:-20}
sudo mkdir -p $D && sudo chown "$(id -u)" $D
# lay the file out once (8 GiB), so reads hit written blocks
[ -f $F ] || fio --name=layout --filename=$F --size=8g --rw=write --bs=1m \
  --direct=1 --ioengine=io_uring --iodepth=8 --output-format=terse >/dev/null
run() { # name engine direct rw bs qd [extra fio flags]
  n=$1 e=$2 d=$3 rw=$4 bs=$5 qd=$6; shift 6
  [ "$d" = 0 ] && sudo sh -c 'echo 3 > /proc/sys/vm/drop_caches'
  fio --name=$n --filename=$F --size=8g --ioengine=$e --direct=$d --rw=$rw \
    --bs=$bs --iodepth=$qd --time_based --runtime=$RT --output-format=json "$@" |
  python3 ~/fioparse.py "$n" "$L"
}
run randread-4k-qd1-uring    io_uring 1 randread  4k 1
run randread-4k-qd1-psync    psync    1 randread  4k 1
run randread-4k-qd1-buffered psync    0 randread  4k 1
run randread-4k-qd32-uring   io_uring 1 randread  4k 32
run randwrite-4k-qd1-uring   io_uring 1 randwrite 4k 1
run randwrite-4k-qd32-uring  io_uring 1 randwrite 4k 32
run seqread-128k-qd32        io_uring 1 read      128k 32
run seqwrite-128k-qd32       io_uring 1 write     128k 32
run randwrite-8k-fdatasync   psync    0 randwrite 8k 1 --fdatasync=1
run seqwrite-8k-fdatasync    psync    0 write     8k 1 --fdatasync=1
run seqwrite-8k-direct-fdsync psync   1 write     8k 1 --fdatasync=1
run seqwrite-8k-odsync       psync    0 write     8k 1 --sync=dsync
