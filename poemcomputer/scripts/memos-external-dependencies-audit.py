"""Read-only package inventory plus isolated Redis and Windows argv probes.

No user configuration, existing service, network API, or persistent memory is used.
Only the Redis child created here is terminated. Temporary fixtures are retained.
"""
import json
import hashlib
from pathlib import Path
import socket
import subprocess
import sys
import tempfile
import time

ROOT = Path(__file__).resolve().parents[1]
HIDDEN = getattr(subprocess, "CREATE_NO_WINDOW", 0)


def read_reply(stream):
    line = stream.readline()
    kind, value = line[:1], line[1:-2]
    if kind == b"-":
        return {"error": value.decode()}
    if kind == b"+":
        return value.decode()
    if kind == b":":
        return int(value)
    if kind == b"$":
        length = int(value)
        if length < 0:
            return None
        data = stream.read(length)
        stream.read(2)
        return data.decode()
    if kind == b"*":
        return [read_reply(stream) for _ in range(int(value))]
    raise RuntimeError("Invalid fixture reply")


def redis_probe():
    executable = ROOT / "dist/services/redis/redis-server.exe"
    if not executable.is_file():
        return {"skipped": "Bundled Redis executable absent"}
    version = subprocess.check_output(
        [str(executable), "--version"], timeout=5, creationflags=HIDDEN
    ).decode().strip()
    fixture = Path(tempfile.mkdtemp(prefix="poem-redis-audit-"))
    with socket.socket() as reservation:
        reservation.bind(("127.0.0.1", 0))
        port = reservation.getsockname()[1]
    config = fixture / "redis.conf"
    config.write_text(
        f'bind 127.0.0.1\nport {port}\nsave ""\nappendonly no\n', encoding="ascii"
    )
    child = subprocess.Popen(
        [str(executable), str(config)], cwd=fixture,
        stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, creationflags=HIDDEN,
    )

    def command(*args):
        with socket.create_connection(("127.0.0.1", port), timeout=2) as client:
            parts = [str(arg).encode() for arg in args]
            client.sendall(
                b"*" + str(len(parts)).encode() + b"\r\n"
                + b"".join(b"$" + str(len(p)).encode() + b"\r\n" + p + b"\r\n" for p in parts)
            )
            with client.makefile("rb") as stream:
                return read_reply(stream)

    try:
        for _ in range(100):
            if child.poll() is not None:
                raise RuntimeError("Isolated Redis exited")
            try:
                if command("PING") == "PONG":
                    break
            except OSError:
                time.sleep(0.05)
        else:
            raise RuntimeError("Isolated Redis startup timed out")
        result = {"version": version, "ping": command("PING")}
        result["xautoclaim_capability"] = command("COMMAND", "INFO", "XAUTOCLAIM")
        result["group"] = command("XGROUP", "CREATE", "audit", "workers", "0", "MKSTREAM")
        result["reclaim"] = command("XAUTOCLAIM", "audit", "workers", "owner", 30000, "0-0", "COUNT", 1)
        identifier = command("XADD", "audit", "*", "item_id", "fixture")
        command("XREADGROUP", "GROUP", "workers", "owner", "COUNT", 1, "STREAMS", "audit", ">")
        result["ack"] = command("XACK", "audit", "workers", identifier)
        result["length_after_ack"] = command("XLEN", "audit")
        result["xrange_exclusive"] = command("XRANGE", "audit", "(" + identifier, "+", "COUNT", 1000)
        return result
    finally:
        child.terminate()
        try:
            child.wait(timeout=5)
        except subprocess.TimeoutExpired:
            child.kill()
            child.wait(timeout=5)


def ps_literal(value):
    return "'" + str(value).replace("'", "''") + "'"


def argv_probe():
    fixture = Path(tempfile.mkdtemp(prefix="poem-native-argv-audit-"))
    helper, output = fixture / "argv.py", fixture / "argv.json"
    helper.write_text("import json,sys\nprint(json.dumps(sys.argv[1:]))\n", encoding="ascii")
    # Reproduce production Start-Process array semantics. Quote the helper path
    # so this fixture also works when the user's temp root contains spaces.
    expected = ["-o", "-h 127.0.0.1 -p 25432 -c app.poemai_instance=fixture", "-D", r"C:\Poem AI\pgdata"]
    arguments = ['"' + str(helper) + '"'] + expected
    script = (
        "$ErrorActionPreference='Stop';$p=Start-Process -FilePath " + ps_literal(sys.executable)
        + " -ArgumentList @(" + ",".join(ps_literal(arg) for arg in arguments) + ")"
        + " -WindowStyle Hidden -Wait -PassThru -RedirectStandardOutput " + ps_literal(output)
        + ";if($p.ExitCode -ne 0){throw 'argv fixture failed'}"
    )
    subprocess.run(["powershell.exe", "-NoProfile", "-NonInteractive", "-Command", script], check=True, timeout=15, creationflags=HIDDEN)
    actual = json.loads(output.read_text(encoding="utf-8-sig"))
    return {"expected": expected, "actual": actual, "preserved": actual == expected}


def inventory():
    postgres = ROOT / "dist/services/postgres"
    candidates = ["share/extension/vector.control", "share/postgresql/extension/vector.control", "lib/vector.dll"]
    scripts = ["scripts/memos-local-services.ps1", "dist/memos-local-services.ps1"]
    return {
        "postgres_present": postgres.is_dir(),
        "pgvector_files": {name: (postgres / name).is_file() for name in candidates},
        "manager_sha256": {name: hashlib.sha256((ROOT / name).read_bytes()).hexdigest() if (ROOT / name).is_file() else None for name in scripts},
    }


if __name__ == "__main__":
    print(json.dumps({"inventory": inventory(), "redis": redis_probe(), "native_argv": argv_probe()}, ensure_ascii=True, indent=2))
