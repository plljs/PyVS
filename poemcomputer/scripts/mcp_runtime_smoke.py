"""Read-only bundled MCP handshake check; does not invoke CAD operations."""
import asyncio
import os
from pathlib import Path
from mcp import ClientSession, StdioServerParameters
from mcp.client.stdio import stdio_client

ROOT = Path(__file__).resolve().parents[1] / "crates/poem-gui/resources"

async def check(name, python, script, extra):
    env = dict(os.environ)
    env.update(PYTHONUTF8="1", PYTHONIOENCODING="utf-8", POEMAI_BUNDLE_ROOT=str(ROOT))
    env.update(extra)
    parameters = StdioServerParameters(command=str(python), args=["-u", str(script)], env=env)
    async with asyncio.timeout(60):
        async with stdio_client(parameters) as (reader, writer):
            async with ClientSession(reader, writer) as session:
                await session.initialize()
                result = await session.list_tools()
                print(f"{name}: initialized, {len(result.tools)} tools", flush=True)

async def main():
    for name, python, script, extra in [
        ("SolidWorks", ROOT / "python/python.exe", ROOT / "mcp/solidworks-automation/mcp-server/server.py", {}),
        ("KiCad", ROOT / "kicad/Python311/python.exe", ROOT / "mcp/kicad/python/kicad_interface.py", {
            "POEMAI_KICAD_ROOT": str(ROOT / "kicad"),
            "POEMAI_KICAD_BIN": str(ROOT / "kicad/bin"),
            "POEMAI_KICAD_SITE_PACKAGES": str(ROOT / "kicad/bin/Lib/site-packages"),
            "PYTHONPATH": os.pathsep.join(map(str, [ROOT / "kicad/bin/Lib/site-packages", ROOT / "kicad/bin", ROOT / "mcp/kicad/python"])),
            "KICAD_BACKEND": "ipc", "KICAD_AUTO_LAUNCH": "false",
        }),
    ]:
        try:
            await check(name, python, script, extra)
        except Exception as exc:
            print(f"{name}: FAILED: {exc!r}", flush=True)
            raise

asyncio.run(main())
