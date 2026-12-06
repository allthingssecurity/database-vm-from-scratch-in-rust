#!/bin/sh
# The same two strings sorted by glibc's en_US.UTF-8 collation in Ubuntu
# 18.04 (glibc 2.27) and Ubuntu 24.04 (glibc 2.39), and by C.
for img in ubuntu:18.04 ubuntu:24.04; do
  sudo docker run --rm "$img" sh -c '
    export DEBIAN_FRONTEND=noninteractive
    apt-get update -qq >/dev/null && apt-get install -y -qq locales >/dev/null 2>&1
    sed -i "s/^# en_US.UTF-8/en_US.UTF-8/" /etc/locale.gen && locale-gen >/dev/null
    echo "$(. /etc/os-release; echo $PRETTY_NAME), $(ldd --version | head -1)"
    printf "%s\n" 11 1-1 | LC_ALL=en_US.UTF-8 sort | tr "\n" " "; echo "(en_US.UTF-8)"
    printf "%s\n" 11 1-1 | LC_ALL=C sort | tr "\n" " "; echo "(C)"'
done
