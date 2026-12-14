#!/bin/sh
set -eu
task_workspace=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
task_root="$task_workspace/.memos-services/postgres-linux"
task_key=$(printf '%s' "$task_workspace" | sha256sum | cut -c1-16)
task_data="${XDG_DATA_HOME:-$HOME/.local/share}/poem-memos-postgres-$task_key"
task_bin="$task_root/root/usr/lib/postgresql/18/bin"
task_share="$task_root/root/usr/share/postgresql/18"
task_lib="$task_root/root/usr/lib/postgresql/18/lib"
export LD_LIBRARY_PATH="$task_root/root/usr/lib/x86_64-linux-gnu"
export PGHOST=127.0.0.1 PGPORT=26432 PGUSER=memos PGDATABASE=postgres
umask 077
mkdir -p "$task_data"
if [ "${1:-}" = stop ]; then
    "$task_bin/pg_ctl" -D "$task_data" -m fast -w stop
    exit
fi
if [ ! -s "$task_root/password.txt" ]; then
    head -c 24 /dev/urandom | od -An -tx1 | tr -d ' \n' > "$task_root/password.txt"
fi
export PGPASSWORD=$(cat "$task_root/password.txt")
if [ ! -s "$task_data/PG_VERSION" ]; then
    # Remove only an empty socket directory left by an interrupted first start.
    rmdir "$task_data/socket" 2>/dev/null || true
    "$task_bin/initdb" -D "$task_data" -L "$task_share" -U memos --pwfile="$task_root/password.txt" --auth-local=scram-sha-256 --auth-host=scram-sha-256 --encoding=UTF8 --locale=C
fi
mkdir -p "$task_data/socket"
# Debian's control file references its installed libdir. Rewrite only our
# extracted package copy so this instance needs no global package installation.
sed "s|\$libdir/vector|$task_lib/vector|" "$task_share/extension/vector.control" > "$task_data/vector.control"
mkdir -p "$task_data/extensions/extension"
cp "$task_share"/extension/vector* "$task_data/extensions/extension/"
cp "$task_data/vector.control" "$task_data/extensions/extension/vector.control"
if ! "$task_bin/pg_ctl" -D "$task_data" status >/dev/null 2>&1; then
    "$task_bin/pg_ctl" -D "$task_data" -l "$task_data/server.log" -o "-h 127.0.0.1 -p 26432 -k $task_data/socket -c shared_buffers=32MB -c max_connections=30 -c extension_control_path=$task_data/extensions -c dynamic_library_path=$task_lib" -w start
fi
"$task_bin/psql" -v ON_ERROR_STOP=1 -c 'CREATE EXTENSION IF NOT EXISTS vector' -c 'SELECT version(), extversion FROM pg_extension WHERE extname = '\''vector'\'';'
printf '%s\n' "$task_data" > "$task_root/data-path.txt"
