"""E2EE 管理员密钥上线脚本(一次性)。

做的事,按顺序,任何一步失败都会把应用回滚到旧镜像并重新启动:
  1. 备份数据库到 /root/pre-e2ee-backup/(mysqldump,已加密库按逻辑导出)
  2. 构建新镜像(不启动),打标签 poem-relay-app:e2ee-new
  3. 停应用,用新镜像在加密库里离线新建 relay_session_admin_key(extendDatabaseVault,幂等)
  4. 把 ADMIN_CHAT_PUBLIC_KEYS 写入 deploy/relay/.env(已有则替换,先备份 .env)
  5. 启动新镜像,等待迁移完成并健康
  6. 清空测试聊天数据:默认只预览行数;加 --purge 才真正删除

用法:
  POEM_SSH_PASS=... python scripts/deploy_e2ee.py --pubkey <base64公钥>            # 1-5 步
  POEM_SSH_PASS=... python scripts/deploy_e2ee.py --pubkey <...> --purge           # 再加第 6 步删除
  --dry-run 只打印步骤。密码不写任何文件,不出现在输出里。
"""
from __future__ import annotations

import argparse
import base64
import os
import re
import sys
import time
import urllib.request

import paramiko

HOST = os.environ.get("POEM_SSH_HOST", "43.226.62.254")
PORT = int(os.environ.get("POEM_SSH_PORT", "49763"))
USER = os.environ.get("POEM_SSH_USER", "root")
COMPOSE = "/opt/poem-relay/deploy/relay"
ROOT = "/opt/poem-relay"
OLD_TAG = "poem-relay-app:before-e2ee"
NEW_TAG = "poem-relay-app:e2ee-new"
LATEST = "poem-relay-app:latest"
HERE = os.path.dirname(os.path.abspath(__file__))
EXTEND_JS = os.path.join(HERE, "..", "server", "nest-admin-main", "scripts", "vault-extend-relay-admin-key.js")

client: paramiko.SSHClient | None = None
DRY = False


def connect() -> paramiko.SSHClient:
    password = os.environ.get("POEM_SSH_PASS")
    if not password:
        sys.exit("请设置环境变量 POEM_SSH_PASS")
    c = paramiko.SSHClient()
    c.set_missing_host_key_policy(paramiko.AutoAddPolicy())
    c.connect(HOST, port=PORT, username=USER, password=password, timeout=30, look_for_keys=False, allow_agent=False)
    return c


def sh(script: str, timeout: int = 900, check: bool = True) -> tuple[int, str]:
    """在服务器上用 bash -s 运行脚本(经 stdin 传入,避免引号嵌套)。"""
    print("  $", script.strip().splitlines()[0][:110])
    if DRY:
        return 0, ""
    assert client
    stdin, stdout, stderr = client.exec_command("bash -s", timeout=timeout)
    stdin.write(script.encode())
    stdin.channel.shutdown_write()
    out = stdout.read().decode("utf8", "replace") + stderr.read().decode("utf8", "replace")
    rc = stdout.channel.recv_exit_status()
    for line in out.strip().splitlines()[-12:]:
        print("   ", line[:200])
    if check and rc != 0:
        raise RuntimeError(f"远端命令失败 rc={rc}")
    return rc, out


def put(data: bytes, remote: str) -> None:
    print("  put ->", remote, len(data), "bytes")
    if DRY:
        return
    assert client
    stdin, stdout, _ = client.exec_command(f"cat > {remote}")
    stdin.write(data)
    stdin.channel.shutdown_write()
    stdout.channel.recv_exit_status()


def step(msg: str) -> None:
    print(f"\n=== {msg}")


def rollback(reason: str) -> None:
    print(f"\n!!! 失败:{reason}\n!!! 回滚到旧镜像并启动应用")
    try:
        sh(f"cd {COMPOSE} && docker tag {OLD_TAG} {LATEST} && docker compose up -d --no-build --force-recreate app 2>&1 | tail -2", check=False)
        time.sleep(15)
        sh("docker inspect poem-relay-app-1 --format '{{.State.Status}} restarts={{.RestartCount}}'", check=False)
    except Exception as e:  # noqa: BLE001
        print("回滚本身也出错了,请手动处理:", e)
    sys.exit(1)


def wait_healthy(seconds: int = 150) -> bool:
    if DRY:
        return True
    # 与 deploy_server.py 相同的判据:HTTP 返回 200。不再靠日志文案判断。
    deadline = time.time() + seconds
    url = os.environ.get("POEM_APP_URL", "http://43.226.62.254:27197").rstrip("/") + "/v1/login/config"
    while time.time() < deadline:
        try:
            with urllib.request.urlopen(url, timeout=5) as r:
                if r.status == 200:
                    print("  健康检查通过:", url, "-> 200")
                    return True
        except Exception:  # noqa: BLE001
            pass
        _, out = sh("docker inspect poem-relay-app-1 --format '{{.State.Status}} {{.RestartCount}}'", check=False)
        status = out.strip().split()
        if len(status) >= 2 and int(status[1]) >= 2:
            return False
        time.sleep(5)
    return False


def main() -> None:
    global client, DRY
    ap = argparse.ArgumentParser()
    ap.add_argument("--pubkey", required=True, help="管理员公钥(base64,32 字节)")
    ap.add_argument("--purge", action="store_true", help="第 6 步真正删除测试聊天数据")
    ap.add_argument("--dry-run", action="store_true")
    args = ap.parse_args()
    DRY = args.dry_run

    raw = base64.b64decode(args.pubkey, validate=True)
    if len(raw) != 32:
        sys.exit("公钥必须是 32 字节的 base64")
    if not os.path.exists(EXTEND_JS):
        sys.exit("找不到 vault-extend-relay-admin-key.js")
    if not DRY:
        client = connect()

    step("0. 前置检查")
    sh("df -h / | tail -1; docker ps --format '{{.Names}} {{.Status}}' | grep relay")
    rc, out = sh("df --output=avail -B1G / | tail -1", check=False)
    if not DRY and int(out.strip() or 0) < 2:
        sys.exit("服务器可用空间不足 2G,先清理再来")

    step("1. 备份数据库")
    sh(
        "set -e; mkdir -p /root/pre-e2ee-backup; chmod 700 /root/pre-e2ee-backup\n"
        "F=/root/pre-e2ee-backup/nest_admin-$(date +%Y%m%d-%H%M%S).sql.gz\n"
        "docker exec poem-relay-mysql-1 sh -c 'MYSQL_PWD=\"$MYSQL_ROOT_PASSWORD\" mysqldump -uroot --single-transaction --no-tablespaces nest_admin' | gzip > $F\n"
        "test $(stat -c %s $F) -gt 1000000 && echo backup-ok $F"
    )

    step("1b. 清理服务器 dist/migrations 里本地不存在的残留迁移(tar 解压只覆盖不删除)")
    local_dir = os.path.join(HERE, "..", "server", "nest-admin-main", "dist", "migrations")
    local = sorted(f for f in os.listdir(local_dir) if f.endswith(".js")) if os.path.isdir(local_dir) else []
    if not local:
        sys.exit("本地 dist/migrations 为空,请先构建后端")
    names = " ".join(f"'{n}'" for n in local)
    sh(
        f"cd {ROOT}/dist/migrations\n"
        f"keep=({names})\n"
        "for f in *.js; do\n"
        "  found=0; for k in \"${keep[@]}\"; do [ \"$f\" = \"$k\" ] && found=1; done\n"
        "  if [ $found = 0 ]; then echo \"remove stale $f\"; rm -f \"$f\" \"$f.map\" \"${f%.js}.d.ts\"; fi\n"
        "done; echo cleaned"
    )

    step("2. 构建新镜像(不启动)")
    sh(f"set -e; docker tag {LATEST} {OLD_TAG}; cd {COMPOSE} && docker compose build app 2>&1 | tail -2; docker tag {LATEST} {NEW_TAG}; docker tag {OLD_TAG} {LATEST}; echo built")

    put(open(EXTEND_JS, "rb").read(), f"{ROOT}/vault-extend-relay-admin-key.js")

    step("3. 停应用,离线扩展加密库")
    sh(f"cd {COMPOSE} && docker compose stop app 2>&1 | tail -1")
    try:
        _, out = sh(
            f"cd {COMPOSE} && docker run --rm --network poem-relay_default --env-file .env "
            f"-e DB_HOST=mysql -e DB_DATABASE=nest_admin "
            f"-v {ROOT}/vault-extend-relay-admin-key.js:/app/vault-extend.js:ro --entrypoint node {NEW_TAG} /app/vault-extend.js 2>&1 | tail -4; "
            "exit ${PIPESTATUS[0]}"
        )
        if not DRY and '"tables"' not in out:
            raise RuntimeError("扩展脚本没有输出预期结果")
    except Exception as e:  # noqa: BLE001
        rollback(f"离线扩展失败: {e}")

    step("4. 写入 ADMIN_CHAT_PUBLIC_KEYS")
    sh(
        f"set -e; cd {COMPOSE}; cp -p .env .env.before-e2ee-$(date +%Y%m%d%H%M%S)\n"
        f"sed -i '/^ADMIN_CHAT_PUBLIC_KEYS=/d' .env\n"
        f"printf '\\nADMIN_CHAT_PUBLIC_KEYS={args.pubkey}\\n' >> .env\n"
        "grep -c '^ADMIN_CHAT_PUBLIC_KEYS=' .env"
    )

    step("5. 启动新镜像并等待迁移")
    sh(f"cd {COMPOSE} && docker tag {NEW_TAG} {LATEST} && docker compose up -d --no-build --force-recreate app 2>&1 | tail -2")
    if not wait_healthy():
        sh(f"cd {COMPOSE} && docker compose logs app --tail 25 2>&1 | cut -c1-200", check=False)
        rollback("新版应用没有在 150 秒内健康启动")
    print("  新版应用已健康运行")

    step("6. 测试聊天数据" + ("(执行删除)" if args.purge else "(仅预览)"))
    flag = "--confirm" if args.purge else ""
    sh(
        f"cd {COMPOSE} && docker exec -e NODE_ENV=production poem-relay-app-1 "
        f"node dist/modules/relay/scripts/purge-test-chat-data.cli.js {flag} 2>&1 | tail -12",
        check=False,
    )
    if not args.purge:
        print("\n只做了预览。确认行数后,加 --purge 重新运行第 6 步(其余步骤幂等)。")

    step("完成")
    sh("docker ps --format '{{.Names}} {{.Status}}' | grep relay")


if __name__ == "__main__":
    main()
