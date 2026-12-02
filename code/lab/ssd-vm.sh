#!/bin/sh
# Create a VM with one local NVMe SSD (375 GB) for the storage and benchmark
# chapters, and mount the SSD at /mnt/ssd. Not free: n1-standard-1 is about
# 9 cents an hour with the SSD, n2-standard-2 about 14 (see chapter 2).
# The SSD's data survives a reboot or reset, but not a stop or a delete.
# Usage: ./ssd-vm.sh NAME [MACHINE [GCLOUD-FLAGS...]]
set -e
. "$(dirname "$0")/env.sh"
NAME=${1:?usage: ssd-vm.sh NAME [MACHINE [GCLOUD-FLAGS...]]}
MACHINE=${2:-n2-standard-2}
shift; [ $# -gt 0 ] && shift
case $MACHINE in
  c3-*|c3d-*) DISK=${DISK:-pd-balanced} ;;
  *) DISK=${DISK:-pd-standard} ;;
esac
gcloud compute instances create "$NAME" --project="$PROJECT" --zone="$ZONE" \
  --machine-type="$MACHINE" --local-ssd=interface=NVME \
  --image-family="$IMAGE_FAMILY" --image-project="$IMAGE_PROJECT" \
  --boot-disk-size=30GB --boot-disk-type="$DISK" "$@"
cd "$(dirname "$0")"
./wait.sh "$NAME" && ./copy-to.sh "$NAME" inside-ssd-mount.sh &&
  ./on.sh "$NAME" 'sh inside-ssd-mount.sh'
