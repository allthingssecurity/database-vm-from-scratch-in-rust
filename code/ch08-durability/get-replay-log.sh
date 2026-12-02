#!/bin/sh
# Chapter 8, Linux only: fetch xfstests and build replay-log, the tool
# that replays a dm-log-writes log onto a disk (src/log-writes). Prints
# the commit it was built from.
set -e
cd "$HOME"
[ -d xfstests ] ||
  git clone -q --depth 1 https://git.kernel.org/pub/scm/fs/xfs/xfstests-dev.git xfstests
cd xfstests/src/log-writes
git log -1 --format='xfstests %H (%cs)'
cc -O2 -o replay-log replay-log.c log-writes.c
ls -l replay-log | awk '{ print $NF, $5, "bytes" }'
