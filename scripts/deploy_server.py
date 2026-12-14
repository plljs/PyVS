#!/usr/bin/env python3
"""一键构建并部署中继服务器(官网 + 后台前端 + Nest 后端)到远程机器。

流程:
  1. 构建官网(website) -> out -> nest-admin-main/website
  2. 构建后台前端(vue3-antdv-admin-main) -> 拷到 nest-admin-main/web
  3. 构建 nest-admin(nest build) -> dist
  4. 通过 SSH(paramiko)把 dist / web / website / deploy / package.json 等打包上传
  5. 在服务器上 docker compose build app && up -d app
  6. 等待服务起来,检查数据库迁移、健康探测(/v1/login/config)

用法:
  python deploy_server.py                 完整流程
  python deploy_server.py --skip-frontend 不重新构建后台前端(只改了后端时更快)
  python deploy_server.py --skip-website  不重新构建官网(只改了后台或后端时更快)
  python deploy_server.py --skip-build    不构建,只上传已有的 dist/web 并重启
  python deploy_server.py --no-restart    只上传,不重建/重启容器
  python deploy_server.py --dry-run       只打印要做什么,不执行

连接参数(环境变量,均可省略):
  POEM_SSH_HOST  默认 43.226.62.254
  POEM_SSH_PORT  默认 49763
  POEM_SSH_USER  默认 root
  POEM_SSH_PASS  服务器密码;没设置会在终端里提示输入(不会写进任何文件)
  POEM_APP_URL   部署后的健康检查地址,默认 http://43.226.62.254:27197
  POEM_REMOTE_DIR 服务器上的部署目录,默认 /opt/poem-relay
依赖: pip install paramiko
"""
from __future__ import annotations

import argparse
import paramiko
import getpass
import io
import os
import shutil
import subprocess
import sys
import tarfile
import time
import urllib.request
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
SERVER_DIR = ROOT / "server"
BACKEND = SERVER_DIR / "nest-admin-main"
FRONTEND = SERVER_DIR / "vue3-antdv-admin-main"
WEBSITE = SERVER_DIR / "website"

HOST = os.environ.get("POEM_SSH_HOST", "43.226.62.254")
PORT = int(os.environ.get("POEM_SSH_PORT", "49763"))
USER = os.environ.get("POEM_SSH_USER", "root")
APP_URL = os.environ.get("POEM_APP_URL", "http://43.226.62.254:27197").rstrip("/")
REMOTE = os.environ.get("POEM_REMOTE_DIR", "/opt/poem-relay")
COMPOSE_DIR = f"{REMOTE}/deploy/relay"

UPLOAD_ITEMS = ["dist", "web", "website", "deploy", "package.json", "pnpm-lock.yaml", "wait-for-it.sh", ".npmrc"]
# 服务器自己维护的运行配置：发布包不得覆盖。compose 里写死了服务器的 keyring 路径等，加密存储配置同理。
SERVER_OWNED = {"deploy/relay/docker-compose.yml", "deploy/relay/storage-encryption"}
SKIP_PARTS = {"node_modules", ".git", "logs", "__data"}


def step(msg: str) -> None:
    print(f"\n=== {msg}", flush=True)


def run(cmd: list[str] | str, cwd: Path, dry: bool) -> None:
    shown = cmd if isinstance(cmd, str) else " ".join(cmd)
    print(f"  $ {shown}   (in {cwd})", flush=True)
    if dry:
        return
    rc = subprocess.call(cmd, cwd=str(cwd), shell=isinstance(cmd, str))
    if rc != 0:
        sys.exit(f"命令失败(退出码 {rc}): {shown}")


def pnpm() -> list[str]:
    exe = shutil.which("pnpm") or shutil.which("pnpm.cmd")
    if exe:
        return [exe]
    npx = shutil.which("npx") or shutil.which("npx.cmd")
    if npx:
        return [npx, "pnpm"]
    sys.exit("找不到 pnpm 或 npx,请先安装 Node.js 和 pnpm(npm i -g pnpm)。")


def npm() -> list[str]:
    exe = shutil.which("npm") or shutil.which("npm.cmd")
    if exe:
        return [exe]
    sys.exit("找不到 npm,请先安装 Node.js。")


def build(skip_frontend: bool, skip_website: bool, dry: bool) -> None:
    if not skip_website:
        step("构建官网 (website)")
        # 每次都 install：目录搬迁或依赖变更后 node_modules 链接可能失效
        # react-intersection-observer 的 peer 声明还不含 React 19，需要 --legacy-peer-deps
        run(npm() + ["install", "--legacy-peer-deps"], WEBSITE, dry)
        # next.config.js 使用 output: 'export'，next build 会直接生成 out/。
        # Next 16 已移除 next export，不能再重复执行 npx next export。
        run(npm() + ["run", "build"], WEBSITE, dry)
        step("拷贝官网静态产物到 nest-admin-main/website")
        print(f"  {WEBSITE / 'out'} -> {BACKEND / 'website'}")
        if not dry:
            out = WEBSITE / "out"
            if not (out / "index.html").exists():
                sys.exit("官网构建没有产出 out/index.html")
            target = BACKEND / "website"
            if target.exists():
                shutil.rmtree(target)
            shutil.copytree(out, target)
    if not skip_frontend:
        step("构建后台前端 (vue3-antdv-admin-main)")
        run(pnpm() + ["install", "--ignore-scripts"], FRONTEND, dry)
        run(pnpm() + ["build:plugins"], FRONTEND, dry)
        run(pnpm() + ["build"], FRONTEND, dry)
        step("拷贝前端产物到 nest-admin-main/web")
        print(f"  {FRONTEND / 'dist'} -> {BACKEND / 'web'}")
        if not dry:
            dist = FRONTEND / "dist"
            if not (dist / "index.html").exists():
                sys.exit("前端构建没有产出 dist/index.html")
            web = BACKEND / "web"
            if web.exists():
                shutil.rmtree(web)
            shutil.copytree(dist, web)
    step("构建后端 (nest build)")
    run(pnpm() + ["install", "--ignore-scripts"], BACKEND, dry)
    run(pnpm() + ["run", "build"], BACKEND, dry)
    if not dry and not (BACKEND / "dist" / "main.js").exists():
        sys.exit("后端构建没有产出 dist/main.js")


def connect(dry: bool):
    if dry:
        return None
    try:
        import paramiko  # noqa: PLC0415
    except ImportError:
        sys.exit("缺少依赖: pip install paramiko")
    password = os.environ.get("POEM_SSH_PASS") or getpass.getpass(f"{USER}@{HOST}:{PORT} 的密码: ")
    client = paramiko.SSHClient()
    client.set_missing_host_key_policy(paramiko.AutoAddPolicy())
    last: Exception | None = None
    # 这台服务器偶尔会在握手阶段断开,自动重试
    for i in range(8):
        try:
            client.connect(HOST, port=PORT, username=USER, password=password, timeout=30,
                           banner_timeout=60, auth_timeout=60, allow_agent=False, look_for_keys=False)
            return client
        except Exception as e:  # noqa: BLE001
            last = e
            print(f"  连接失败({e.__class__.__name__}),{3 + i * 2}s 后重试 ({i + 1}/8)", flush=True)
            time.sleep(3 + i * 2)
    sys.exit(f"无法连接服务器: {last}")


def remote(client, command: str, dry: bool, timeout: int = 900, show: bool = True) -> tuple[int, str]:
    print(f"  # {command}", flush=True)
    if dry:
        return 0, ""
    _, out, err = client.exec_command(command, timeout=timeout)
    text = out.read().decode("utf-8", "replace") + err.read().decode("utf-8", "replace")
    rc = out.channel.recv_exit_status()
    if show and text.strip():
        print("    " + text.strip().replace("\n", "\n    "), flush=True)
    return rc, text


def keep_upload_item(ti: tarfile.TarInfo):
    # 服务器密钥和运行配置只在服务器维护，发布包不能覆盖或携带这些文件。
    parts = ti.name.split('/')
    if any(p in SKIP_PARTS or p.startswith('.env') for p in parts):
        return None
    name = ti.name.rstrip('/')
    if any(name == owned or name.startswith(owned + '/') for owned in SERVER_OWNED):
        return None
    return ti


def upload(client, dry: bool) -> None:
    step("打包并上传")
    buf = io.BytesIO()

    with tarfile.open(fileobj=buf, mode="w:gz") as tar:
        for name in UPLOAD_ITEMS:
            path = BACKEND / name
            if path.exists():
                tar.add(str(path), arcname=name, filter=keep_upload_item)
                print(f"  + {name}")
            else:
                print(f"  - 跳过(不存在): {name}")
    size = buf.tell()
    print(f"  压缩包 {size / 1024 / 1024:.1f} MB")
    if dry:
        return
    data = buf.getvalue()
    remote(client, f"mkdir -p {REMOTE}", dry, show=False)
    # 网络偶尔在长传输中途断开：每次失败后重连并重传，传完用远端文件大小核对，才允许解压。
    for attempt in range(1, 7):
        try:
            sftp = client.open_sftp()
            with sftp.open("/tmp/poem-deploy.tgz", "wb") as f:
                f.set_pipelined(True)
                f.write(data)
            if sftp.stat("/tmp/poem-deploy.tgz").st_size == len(data):
                break
            print(f"  上传大小不符，重试 {attempt}/6")
        except (EOFError, OSError, paramiko.SSHException) as e:
            print(f"  上传中断({e.__class__.__name__})，重连重试 {attempt}/6", flush=True)
            time.sleep(5 * attempt)
            try:
                client.close()
            except Exception:  # noqa: BLE001
                pass
            client = connect(dry)
    else:
        sys.exit("多次上传都失败，生产未改动")
    rc, text = remote(client, f"tar xzf /tmp/poem-deploy.tgz -C {REMOTE} && rm -f /tmp/poem-deploy.tgz && echo uploaded", dry)
    if rc != 0 or "uploaded" not in text:
        sys.exit("解压失败")


def restart(client, dry: bool) -> None:
    step("重建镜像并重启应用容器")
    rc, _ = remote(client, f"cd {COMPOSE_DIR} && docker compose build app 2>&1 | tail -3", dry, timeout=1200)
    if rc != 0:
        sys.exit("docker compose build 失败")
    rc, _ = remote(client, f"cd {COMPOSE_DIR} && docker compose up -d app 2>&1 | tail -3", dry)
    if rc != 0:
        sys.exit("docker compose up 失败")


def verify(client, dry: bool) -> None:
    step("等待服务就绪并检查")
    if dry:
        return
    url = f"{APP_URL}/v1/login/config"
    ok = False
    for i in range(40):
        try:
            with urllib.request.urlopen(url, timeout=5) as r:
                if r.status == 200:
                    print(f"  健康检查通过: {url} -> 200 ({r.read().decode()[:80]})")
                    ok = True
                    break
        except Exception:  # noqa: BLE001
            pass
        time.sleep(3)
    if not ok:
        print("  [警告] 120 秒内健康检查没通过,最近日志:")
        remote(client, f"cd {COMPOSE_DIR} && docker compose logs app --tail 30 2>&1 | cut -c1-200", dry)
        sys.exit(1)
    remote(client, f"cd {COMPOSE_DIR} && docker compose logs app 2>&1 | grep -E 'migration|Migration' | tail -3 | cut -c1-160", dry)
    remote(client, f"cd {COMPOSE_DIR} && docker compose ps --format '{{{{.Name}}}} {{{{.Status}}}}'", dry)


def main() -> None:
    ap = argparse.ArgumentParser(description="构建并部署中继服务器")
    ap.add_argument("--skip-frontend", action="store_true", help="不重新构建后台前端")
    ap.add_argument("--skip-website", action="store_true", help="不重新构建官网")
    ap.add_argument("--skip-build", action="store_true", help="不构建,只上传已有产物")
    ap.add_argument("--no-restart", action="store_true", help="只上传,不重启容器")
    ap.add_argument("--dry-run", action="store_true", help="只打印步骤,不执行")
    args = ap.parse_args()

    print(f"目标: {USER}@{HOST}:{PORT}  部署目录 {REMOTE}  健康检查 {APP_URL}")
    if not args.skip_build:
        build(args.skip_frontend, args.skip_website, args.dry_run)
        if not args.dry_run and not (BACKEND / "website" / "index.html").exists():
            sys.exit("官网静态产物不存在，请先构建官网或不要使用 --skip-website")
    elif not args.dry_run:
        if not (BACKEND / "dist" / "main.js").exists():
            sys.exit("--skip-build 但 nest-admin-main/dist 不存在")
        if not (BACKEND / "website" / "index.html").exists():
            sys.exit("--skip-build 但 nest-admin-main/website/index.html 不存在")

    client = connect(args.dry_run)
    try:
        upload(client, args.dry_run)
        if not args.no_restart:
            restart(client, args.dry_run)
            verify(client, args.dry_run)
    finally:
        if client:
            client.close()
    step("部署完成" if not args.dry_run else "dry-run 结束(没有执行任何操作)")


if __name__ == "__main__":
    main()
