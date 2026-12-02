#!/bin/sh
# Create a lab VM.  The defaults stay inside Google's always-free tier:
# one e2-micro with a standard (not balanced or SSD) disk of at most 30 GB.
# Usage: ./free-vm.sh NAME [MACHINE [GCLOUD-FLAGS...]]
#   MACHINE e2-standard-2 makes a building VM (not free: see
#   chapter 2). Extra flags go to `gcloud compute instances create`, for
#   example a VM with hardware performance counters for the profiling chapters:
#   ./free-vm.sh db-pmu c4-standard-4 --performance-monitoring-unit=standard
set -e
. "$(dirname "$0")/env.sh"
NAME=${1:?usage: free-vm.sh NAME [MACHINE [GCLOUD-FLAGS...]]}
MACHINE=${2:-e2-micro}
shift; [ $# -gt 0 ] && shift
# The newer families take no pd-standard disk: C3 needs pd-balanced (or SSD),
# C4 and N4 (the C4 is the one with performance counters) only Hyperdisk.
case $MACHINE in
  c3-*|c3d-*) DISK=${DISK:-pd-balanced} ;;
  c4-*|c4a-*|c4d-*|n4-*) DISK=${DISK:-hyperdisk-balanced} ;;
  *) DISK=${DISK:-pd-standard} ;;
esac
gcloud compute instances create "$NAME" --project="$PROJECT" --zone="$ZONE" \
  --machine-type="$MACHINE" \
  --image-family="$IMAGE_FAMILY" --image-project="$IMAGE_PROJECT" \
  --boot-disk-size=30GB --boot-disk-type="$DISK" "$@"
