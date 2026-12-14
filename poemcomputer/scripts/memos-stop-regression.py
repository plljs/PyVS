"""An unowned live endpoint must produce a shutdown failure, never false success."""
import json
from pathlib import Path
import shutil
import socket
import subprocess
import tempfile

workspace = Path(__file__).resolve().parent.parent
temporary_parent = Path(tempfile.gettempdir()).resolve()
test_root = Path(tempfile.mkdtemp(prefix="memos-stop-regression-")).resolve()
assert test_root.parent == temporary_parent and test_root.name.startswith("memos-stop-regression-")
try:
    for relative in ["scripts/memos-local-services.ps1", "dist/memos-local-services.ps1"]:
        data = test_root / Path(relative).parts[0]
        data.mkdir()
        with socket.socket() as listener:
            listener.bind(("127.0.0.1", 0))
            listener.listen()
            state = {"instance_id": "regression", "services": [{
                "name": "qdrant", "pid": 0, "executable": "unowned-test.exe",
                "process_marker": "unowned-test", "port": listener.getsockname()[1],
                "bolt_port": None, "grpc_port": None,
            }]}
            state_path = data / "services.json"
            state_path.write_text(json.dumps(state), encoding="utf-8")
            result = subprocess.run([
                "powershell.exe", "-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass",
                "-File", str(workspace / relative), "-Action", "stop",
                "-Root", str(test_root / "missing-binaries"), "-DataRoot", str(data),
            ], capture_output=True, timeout=20)
            assert result.returncode != 0, "unowned live endpoints must not be reported stopped"
            remaining = json.loads(state_path.read_text(encoding="utf-8-sig"))
            assert len(remaining["services"]) == 1
            assert remaining["services"][0]["pid"] == 0
            print(f"PASS {relative}: unowned endpoint preserved, shutdown reports failure.")
finally:
    # The only recursive removal is this validated, newly created test directory.
    assert test_root.parent == temporary_parent and test_root.name.startswith("memos-stop-regression-")
    shutil.rmtree(test_root)
