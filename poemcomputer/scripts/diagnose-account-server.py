"""Read-only Poem account diagnostics; --ssh prompts for the existing server password.

No account login, deployment, service restart, data deletion or configuration changes.
"""
from __future__ import annotations

import argparse
from datetime import datetime, timedelta, timezone
import importlib.util
import json
import os
from pathlib import Path
import re
import shlex
from urllib.error import HTTPError, URLError
from urllib.request import urlopen

ROOT = Path(__file__).resolve().parents[1]


def redact(text: str) -> str:
    secret = os.environ.get("POEM_SSH_PASS")
    if secret:
        text = text.replace(secret, "[REDACTED]")
    text = re.sub(r"(?i)(bearer\s+)[^\s\"']+", r"\1[REDACTED]", text)
    text = re.sub(r"(?i)((?:password|passwd|secret|token|authKey|wrappedSecret)\b[\"']?\s*[:=]\s*[\"']?)[^\s,\"'}]+", r"\1[REDACTED]", text)
    text = re.sub(r"([a-z]+://[^\s:/]+:)[^\s@]+@", r"\1[REDACTED]@", text)
    return re.sub(r"\beyJ[A-Za-z0-9_-]+\.[A-Za-z0-9_-]+\.[A-Za-z0-9_-]+\b", "[REDACTED_JWT]", text)


def probe(base: str, path: str) -> dict:
    try:
        with urlopen(base.rstrip("/") + path, timeout=15) as response:
            # Do not retain captcha IDs, images, cookies or successful account data.
            response.read(1024)
            return {"path": path, "status": response.status}
    except HTTPError as error:
        return {"path": path, "status": error.code, "error": redact(error.read(2048).decode("utf-8", "replace"))}
    except (URLError, TimeoutError, OSError) as error:
        return {"path": path, "error": redact(str(error))}


def remote_checks() -> list[tuple[str, str]]:
    redis_probe = """
const Redis = require('ioredis');
const redis = new Redis({host: process.env.REDIS_HOST || 'redis', port: Number(process.env.REDIS_PORT || 6379), password: process.env.REDIS_PASSWORD, db: Number(process.env.REDIS_DB || 0), connectTimeout: 5000, lazyConnect: true, enableOfflineQueue: false, maxRetriesPerRequest: 0, retryStrategy: () => null});
redis.on('error', () => {});
(async () => {
  try {
    await redis.connect();
    console.log('redis_ping=' + await redis.ping());
    const info = await redis.info('persistence');
    for (const line of info.split(/\\r?\\n/)) {
      if (/^(loading|rdb_last_bgsave_status|rdb_bgsave_in_progress|aof_enabled|aof_last_write_status|aof_last_bgrewrite_status):/.test(line)) console.log(line);
    }
  } catch (error) { console.error(error.message); process.exitCode = 1; }
  finally { redis.disconnect(); }
})();
"""
    svg_probe = "const c = require('svg-captcha').create({size:4,noise:3,color:true,width:120,height:44,ignoreChars:'0oO1ilI'}); if (!c.data.includes('<svg')) throw new Error('invalid SVG'); console.log('captcha_renderer=ok');"
    log_filter = "'\\[relay\\]|MISCONF|OOM|READONLY|ECONNREFUSED|NOAUTH|WRONGPASS|ENOSPC|Error:|Timeout|error'"
    return [
        ("disk", "df -h / /var/lib/docker"),
        ("containers", "docker ps --filter label=com.docker.compose.project=poem-relay --format '{{.Names}} | {{.Status}}'"),
        ("account_errors", f"docker logs --since 30m --tail 300 poem-relay-app-1 2>&1 | grep -A 10 -B 1 -E {log_filter} | tail -n 100"),
        ("redis_errors", "docker logs --since 30m --tail 100 poem-relay-redis-1 2>&1 | tail -n 80"),
        ("captcha_renderer", "docker exec poem-relay-app-1 node -e " + shlex.quote(svg_probe)),
        ("redis_persistence", "docker exec poem-relay-app-1 node -e " + shlex.quote(redis_probe)),
    ]


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--ssh", action="store_true", help="Also read server diagnostics; prompts for SSH password privately")
    parser.add_argument("--server", default="https://www.poemai.top:27197")
    args = parser.parse_args()
    report = {"time": datetime.now(timezone(timedelta(hours=8))).isoformat(), "http": [probe(args.server, path) for path in ("/v1/login/config", "/v1/login/captcha")]}
    if args.ssh:
        source = ROOT.parent / "scripts" / "deploy_server.py"
        if not source.is_file():
            raise SystemExit(f"Existing deployment connection helper not found: {source}")
        spec = importlib.util.spec_from_file_location("poem_deployment", source)
        deploy = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(deploy)
        client = deploy.connect(False)
        report["server"] = {}
        try:
            for name, command in remote_checks():
                try:
                    status, output = deploy.remote(client, command, False, timeout=30, show=False)
                    report["server"][name] = {"exit": status, "output": redact(output)}
                except Exception as error:
                    report["server"][name] = {"error": redact(str(error))}
        finally:
            client.close()
    target = ROOT / "target" / "account-server-diagnostics.json"
    target.parent.mkdir(exist_ok=True)
    target.write_text(json.dumps(report, ensure_ascii=False, indent=2), encoding="utf-8")
    print(f"Report: {target}")
    for result in report["http"]:
        print(f"{result['path']}: {result.get('status', result.get('error'))}")


if __name__ == "__main__":
    main()
