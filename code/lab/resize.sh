#!/bin/sh
# Change a lab VM's machine type, e.g. to e2-standard-2 (8 GB) for a build
# or measuring session and back to the free e2-micro afterwards. The disk is
# kept; the VM reboots (so /tmp is emptied), and its external IP may change.
# A local SSD does not survive the stop: its contents are thrown away (set
# KEEP_SSD=1 to have Google preserve them, which is slower and not always
# allowed), and inside-ssd-mount.sh makes a fresh file system afterwards.
# Usage: ./resize.sh NAME MACHINE
set -e
. "$(dirname "$0")/env.sh"
U="usage: resize.sh NAME MACHINE"
NAME=${1:?$U}; TYPE=${2:?$U}
G="--project=$PROJECT --zone=$ZONE"
SSD=$(gcloud compute instances describe "$NAME" $G \
  --format='value(disks[].type)' | grep -c SCRATCH)
if [ "$SSD" -gt 0 ]; then
  [ -n "$KEEP_SSD" ] && D=false || D=true
  gcloud compute instances stop "$NAME" $G --quiet --discard-local-ssd=$D
else
  gcloud compute instances stop "$NAME" $G --quiet
fi
gcloud compute instances set-machine-type "$NAME" $G --machine-type="$TYPE"
gcloud compute instances start "$NAME" $G --quiet
"$(dirname "$0")/wait.sh" "$NAME"
