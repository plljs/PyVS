#!/bin/sh
set -eu
task_workspace=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
task_root="$task_workspace/.memos-services/rabbitmq-linux"
mkdir -p "$task_root/packages" "$task_root/root"
cd "$task_root/packages"
set -- rabbitmq-server libsctp1
for task_package in base crypto eldap inets mnesia os-mon parsetools public-key runtime-tools ssl syntax-tools tools xmerl asn1 snmp ftp tftp; do
    set -- "$@" "erlang-$task_package=1:27.3.4.6+dfsg-1"
done
apt-get download "$@"
cd "$task_root"
for task_archive in packages/*.deb; do
    dpkg-deb -x "$task_archive" root
done
export LD_LIBRARY_PATH="$task_root/root/usr/lib/x86_64-linux-gnu"
ldd root/usr/lib/erlang/erts-*/bin/beam.smp
