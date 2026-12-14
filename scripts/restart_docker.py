#!/usr/bin/env python3
"""SSH 到服务器并重启 poem-relay 的 docker compose 服务。环境变量同 deploy_server.py。"""
import getpass
import os
import sys

import paramiko

HOST = os.environ.get("POEM_SSH_HOST", "43.226.62.254")
PORT = int(os.environ.get("POEM_SSH_PORT", "49763"))
USER = os.environ.get("POEM_SSH_USER", "root")
REMOTE = os.environ.get("POEM_REMOTE_DIR", "/opt/poem-relay")
PASSWORD = os.environ.get("POEM_SSH_PASS") or getpass.getpass(f"{USER}@{HOST} 密码: ")

client = paramiko.SSHClient()
client.set_missing_host_key_policy(paramiko.AutoAddPolicy())
client.connect(HOST, PORT, USER, PASSWORD, timeout=30)
cmd = f"cd {REMOTE}/deploy/relay && docker compose restart && sleep 5 && docker compose ps"
_, out, err = client.exec_command(cmd, timeout=300)
print(out.read().decode("utf-8", "replace"))
print(err.read().decode("utf-8", "replace"))
rc = out.channel.recv_exit_status()
client.close()
sys.exit(rc)
