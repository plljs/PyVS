#!/usr/bin/env bash
# 端到端联调:真实电脑端进程 (poem-android) <-> 自建中继服务器 <-> 手机端 Kotlin 协议层。
#
# 用法:  tools/live-e2e.sh <服务器地址> <poem-android.exe 路径>
# 例:    tools/live-e2e.sh https://www.poemai.top:27197 /d/poem/poemcomputer/target/debug/poem-android.exe
#
# 凭据放在临时目录 (POEM_HAPPY_HOME),不碰你现有的登录;结束后删掉。
# 服务器上会留下一个测试账号和会话,无害。
set -u
SERVER="${1:?server url}"
EXE="${2:?path to poem-android}"
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
TMP="$(mktemp -d)"
LOG="$TMP/computer.log"
export POEM_HAPPY_HOME="$TMP/happy"
trap 'kill "${PID:-0}" 2>/dev/null; rm -rf "$TMP"' EXIT

"$EXE" Androidlogin --server "$SERVER" --cwd "$TMP" --timeout 120 >"$LOG" 2>&1 &
PID=$!

CODE=""
for _ in $(seq 1 60); do
  CODE="$(grep -o 'happy://terminal?[^ ]*' "$LOG" | head -1 | tr -d '\r')"
  [ -n "$CODE" ] && break
  sleep 1
done
if [ -z "$CODE" ]; then echo "电脑端没有打印配对码:"; cat "$LOG"; exit 1; fi
echo "电脑端配对码: ${CODE:0:60}..."

cd "$ROOT"
POEM_LIVE_SERVER="$SERVER" POEM_LIVE_CODE="$CODE" cmd.exe //c "call .\\build.bat :happy-link:test --tests *RelayLiveTest* -i" 2>&1 \
  | iconv -f gbk -t utf-8 2>/dev/null | grep -E "LIVE|PASSED|FAILED|BUILD|Exception"
RC=${PIPESTATUS[0]}

echo "---- 电脑端日志 ----"
sed 's/happy:\/\/terminal?[^ ]*/happy:\/\/terminal?<码已省略>/' "$LOG" | tail -15
exit "$RC"
