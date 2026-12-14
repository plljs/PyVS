#!/bin/sh
set -eu
task_workspace=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
task_root="$task_workspace/.memos-services/rabbitmq-linux"
task_key=$(printf '%s' "$task_workspace" | sha256sum | cut -c1-16)
task_data="${XDG_DATA_HOME:-$HOME/.local/share}/poem-memos-rabbitmq-$task_key"
task_erl="$task_root/root/usr/lib/erlang"
task_rabbit="$task_root/root/usr/lib/rabbitmq/lib/rabbitmq_server-4.0.5"
umask 077
mkdir -p "$task_data/home" "$task_data/log" "$task_data/mnesia"
# Relocate only this extracted Debian launch script, never the system runtime.
sed "s|^[[:space:]]*ROOTDIR=.*|    ROOTDIR=$task_erl|" "$task_erl/bin/erl" > "$task_data/erl-relocated"
cp "$task_data/erl-relocated" "$task_erl/bin/erl"
chmod u+x "$task_erl/bin/erl"
export PATH="$task_erl/bin:$PATH"
export LD_LIBRARY_PATH="$task_root/root/usr/lib/x86_64-linux-gnu"
export HOME="$task_data/home"
export ERL_EPMD_PORT=26469 ERL_EPMD_ADDRESS=127.0.0.1
export RABBITMQ_NODENAME=memos_acceptance@localhost
export RABBITMQ_DIST_PORT=26472
export RABBITMQ_CONFIG_FILE="$task_data/rabbitmq.conf"
export RABBITMQ_MNESIA_DIR="$task_data/mnesia"
export RABBITMQ_MNESIA_BASE="$task_data"
export RABBITMQ_FEATURE_FLAGS_FILE="$task_data/feature_flags"
export ERL_CRASH_DUMP="$task_data/erl_crash.dump"
export RABBITMQ_LOG_BASE="$task_data/log"
export RABBITMQ_PID_FILE="$task_data/rabbitmq.pid"
export RABBITMQ_PLUGINS_DIR="$task_rabbit/plugins"
export RABBITMQ_PLUGINS_EXPAND_DIR="$task_data/plugins"
export RABBITMQ_ENABLED_PLUGINS_FILE="$task_data/enabled_plugins"
export RABBITMQ_SERVER_ADDITIONAL_ERL_ARGS='+S 2:2 +SDcpu 1 +SDio 1'
export RABBITMQ_CTL_ERL_ARGS='+S 1:1 +SDcpu 1 +SDio 1'
if [ "${1:-}" = stop ]; then
    "$task_rabbit/sbin/rabbitmqctl" stop
    exit
fi
if [ ! -s "$task_root/password.txt" ]; then
    head -c 24 /dev/urandom | od -An -tx1 | tr -d ' \n' > "$task_root/password.txt"
fi
export RABBITMQ_DEFAULT_USER=memos
export RABBITMQ_DEFAULT_PASS=$(cat "$task_root/password.txt")
cat > "$task_data/rabbitmq.conf" <<'CONFIG'
listeners.tcp.1 = 127.0.0.1:26473
distribution.listener.interface = 127.0.0.1
loopback_users.guest = true
CONFIG
if [ "${1:-}" = foreground ]; then
    exec "$task_rabbit/sbin/rabbitmq-server"
fi
if "$task_rabbit/sbin/rabbitmq-diagnostics" -q ping >/dev/null 2>&1; then
    echo 'Dedicated RabbitMQ node already running'
else
    "$task_rabbit/sbin/rabbitmq-server" -detached
    task_deadline=$(($(date +%s) + 60))
    until timeout 6 "$task_rabbit/sbin/rabbitmq-diagnostics" -q ping >/dev/null 2>&1; do
        if [ "$(date +%s)" -ge "$task_deadline" ]; then
            echo "Dedicated RabbitMQ startup failed; inspect $task_data/log" >&2
            exit 1
        fi
        sleep 1
    done
fi
"$task_rabbit/sbin/rabbitmq-diagnostics" -q server_version
printf '%s\n' "$task_data" > "$task_root/data-path.txt"
