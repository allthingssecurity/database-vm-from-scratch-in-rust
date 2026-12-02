#!/bin/sh
# Runs inside the lab VM: put ext4 on the local NVMe SSD (once) and mount it
# at /mnt/ssd, also after every reboot (nofail: the VM still boots if the
# SSD is gone, for example after a stop).
set -e
DEV=/dev/disk/by-id/google-local-nvme-ssd-0
[ -e $DEV ] || { echo "no local SSD on this VM"; exit 1; }
sudo blkid $DEV >/dev/null || sudo mkfs.ext4 -q -E nodiscard -L ssd $DEV
sudo mkdir -p /mnt/ssd
grep -q ' /mnt/ssd ' /etc/fstab ||
  echo "LABEL=ssd /mnt/ssd ext4 defaults,nofail 0 2" | sudo tee -a /etc/fstab >/dev/null
sudo systemctl daemon-reload
mountpoint -q /mnt/ssd || sudo mount /mnt/ssd
sudo chown "$(id -u):$(id -g)" /mnt/ssd
findmnt /mnt/ssd
