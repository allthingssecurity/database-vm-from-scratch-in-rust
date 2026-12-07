#!/bin/sh
# Mirror the book's code/ folder (or some chapters of it) to ~/code on a VM.
# Build outputs are left out; the VM keeps its own. tar -m gives every file
# the time it arrives, so cargo rebuilds what changed even when the files
# are older than the VM's last build (an earlier snapshot, pushed later).
# Usage: ./push.sh NAME [chNN-dir ...]
. "$(dirname "$0")/env.sh"
NAME=${1:?usage: push.sh NAME [chNN-dir ...]}; shift
cd "$(dirname "$0")/.." || exit 1
[ $# -gt 0 ] || set -- $(ls -d */ | tr -d /)
# platodb's tests and the chapters' run.sh read programs from earlier
# chapters' folders (ch09-bytecode, ch10-semantics, ...): send every
# chapter folder along with platodb.
case " $* " in *" platodb "*)
  set -- $(printf '%s\n' "$@" $(ls -d ch[0-9]*/ | tr -d /) | sort -u) ;; esac
COPYFILE_DISABLE=1 tar --no-mac-metadata --no-xattrs -czf - --exclude target lab "$@" |
  gcloud compute ssh "$NAME" --project="$PROJECT" --zone="$ZONE" --quiet --verbosity=error \
    --command='mkdir -p ~/code && tar -xzf - -m -C ~/code'
