#!/bin/sh
set -eu
task_workspace=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
task_root="$task_workspace/.memos-services/postgres-linux"
mkdir -p "$task_root/packages" "$task_root/root"
cd "$task_root/packages"
apt-get download postgresql-18 postgresql-client-18 postgresql-18-pgvector libpq5 libnuma1 libicu78 liburing2
cd "$task_root"
for task_archive in packages/*.deb; do
    dpkg-deb -x "$task_archive" root
done
export LD_LIBRARY_PATH="$task_root/root/usr/lib/x86_64-linux-gnu"
ldd root/usr/lib/postgresql/18/bin/postgres
ldd root/usr/lib/postgresql/18/lib/vector.so
if ldd root/usr/lib/postgresql/18/bin/postgres | grep -q 'not found'; then
    echo 'PostgreSQL runtime dependency is missing' >&2
    exit 1
fi
root/usr/lib/postgresql/18/bin/postgres --version
