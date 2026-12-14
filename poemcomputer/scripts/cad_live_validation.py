"""Execute reviewable CAD validation plans against the built stdio MCPs."""
import asyncio
import json
import os
import sys
import time
from pathlib import Path
from mcp import ClientSession, StdioServerParameters
from mcp.client.stdio import stdio_client

ROOT = Path(__file__).resolve().parents[1]
BUNDLE = ROOT / "dist/resources"
OUT = ROOT / "artifacts/cad-live-validation-20261006"
OUT.mkdir(parents=True, exist_ok=True)

def parameters(server):
    base = BUNDLE / "mcp" / server
    values = {
        "POEMAI_MCP_ROOT": base,
        "POEMAI_BUNDLE_ROOT": BUNDLE,
        "POEMAI_PYTHON_EXE": BUNDLE / "python/python.exe",
        "POEMAI_PYTHON_ROOT": BUNDLE / "python",
        "POEMAI_PYTHONPATH": base / "python" if server == "kicad" else base,
        "POEMAI_KICAD_ROOT": BUNDLE / "kicad",
        "POEMAI_KICAD_BIN": BUNDLE / "kicad/bin",
        "POEMAI_KICAD_PYTHON_EXE": BUNDLE / "kicad/Python311/python.exe",
        "POEMAI_KICAD_SITE_PACKAGES": BUNDLE / "kicad/bin/Lib/site-packages",
    }
    text = (base / "mcp.json").read_text(encoding="utf-8-sig")
    for key, value in values.items():
        text = text.replace("${" + key + "}", value.as_posix())
    config = json.loads(text)
    env = dict(os.environ)
    env.update(config["env"])
    env.update(PYTHONUTF8="1", PYTHONIOENCODING="utf-8")
    return StdioServerParameters(command=config["command"], args=config["args"], env=env)

async def run(plan):
    results = []
    async with stdio_client(parameters(plan["server"])) as (reader, writer):
        async with ClientSession(reader, writer) as session:
            await asyncio.wait_for(session.initialize(), 60)
            tools = await session.list_tools()
            catalog = [tool.model_dump(mode="json") for tool in tools.tools]
            (OUT / (plan["server"] + "-tools.json")).write_text(json.dumps(catalog, ensure_ascii=False, indent=2), encoding="utf-8")
            for action in plan.get("actions", []):
                started = time.monotonic()
                print("CALL " + action["name"], flush=True)
                result = await asyncio.wait_for(session.call_tool(action["name"], action.get("arguments", {})), 300)
                item = {"tool": action["name"], "arguments": action.get("arguments", {}), "seconds": round(time.monotonic()-started, 2), "result": result.model_dump(mode="json")}
                results.append(item)
                (OUT / (plan["label"] + "-results.json")).write_text(json.dumps(results, ensure_ascii=False, indent=2), encoding="utf-8")
                print(json.dumps({"tool": action["name"], "seconds": item["seconds"], "isError": result.isError, "content": [getattr(block, "text", "") for block in result.content]}, ensure_ascii=False), flush=True)
                if result.isError:
                    raise RuntimeError("MCP reported error: " + action["name"])
    return results

asyncio.run(run(json.loads(Path(sys.argv[1]).read_text(encoding="utf-8-sig"))))
