#!/bin/sh
set -eu
task_workspace=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
task_root="$task_workspace/.memos-services/redis-linux"
mkdir -p "$task_root/packages" "$task_root/root"
cd "$task_root/packages"
apt-get download redis-server redis-tools liblzf1
cd "$task_root"
for task_archive in packages/*.deb; do
    dpkg-deb -x "$task_archive" root
done
LD_LIBRARY_PATH="$task_root/root/usr/lib/x86_64-linux-gnu" ldd root/usr/bin/redis-server
