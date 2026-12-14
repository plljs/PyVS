#!/bin/sh
set -eu
task_workspace=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
task_root="$task_workspace/.memos-services/redis-linux"
export LD_LIBRARY_PATH="$task_root/root/usr/lib/x86_64-linux-gnu"
task_server="$task_root/root/usr/bin/redis-server"
task_cli="$task_root/root/usr/bin/redis-cli"
mkdir -p "$task_root/data"
umask 077
if [ ! -s "$task_root/password.txt" ]; then
    head -c 24 /dev/urandom | od -An -tx1 | tr -d ' \n' > "$task_root/password.txt"
fi
export REDISCLI_AUTH=$(cat "$task_root/password.txt")
if [ "${1:-}" = stop ]; then
    "$task_cli" -h 127.0.0.1 -p 26379 shutdown save
    exit
fi
if [ -s "$task_root/redis.pid" ] && kill -0 "$(cat "$task_root/redis.pid")" 2>/dev/null; then
    "$task_cli" -h 127.0.0.1 -p 26379 ping
    exit
fi
"$task_server" --bind 127.0.0.1 --port 26379 --protected-mode yes --requirepass "$REDISCLI_AUTH" --daemonize yes --pidfile "$task_root/redis.pid" --dir "$task_root/data" --logfile "$task_root/redis.log" --appendonly yes --appendfsync always --save ''
task_attempt=0
until "$task_cli" -h 127.0.0.1 -p 26379 ping; do
    task_attempt=$((task_attempt+1))
    if [ "$task_attempt" -ge 50 ]; then exit 1; fi
    sleep 0.1
done
