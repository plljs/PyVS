"""Validate live KiCad IPC on a newly created, isolated test board."""
import asyncio
import json
import os
import time
from pathlib import Path
from mcp import ClientSession, StdioServerParameters
from mcp.client.stdio import stdio_client

REPO = Path(__file__).resolve().parents[1]
RES = Path(os.environ.get('POEMAI_TEST_RESOURCES', str(REPO / 'crates/poem-gui/resources')))
OUT = REPO / 'artifacts/kicad-ipc-repair-validation'

async def main():
    OUT.mkdir(parents=True, exist_ok=True)
    env = dict(os.environ, PYTHONUTF8='1', PYTHONIOENCODING='utf-8', POEMAI_WORKSPACE_ROOT=str(OUT),
               POEMAI_KICAD_ROOT=str(RES / 'kicad'), POEMAI_KICAD_BIN=str(RES / 'kicad/bin'),
               POEMAI_KICAD_SITE_PACKAGES=str(RES / 'kicad/bin/Lib/site-packages'),
               KICAD_BACKEND='ipc', KICAD_AUTO_LAUNCH='true', KICAD_SKIP_SYMBOL_WARMUP='1')
    env['PYTHONPATH'] = os.pathsep.join(map(str, [RES / 'kicad/bin/Lib/site-packages', RES / 'kicad/bin', RES / 'mcp/kicad/python']))
    params = StdioServerParameters(command=str(RES / 'kicad/Python311/python.exe'),
                                  args=['-u', str(RES / 'mcp/kicad/python/kicad_interface.py')], env=env, cwd=str(OUT))
    checks = []
    async with asyncio.timeout(180):
        async with stdio_client(params) as (r, w):
            async with ClientSession(r, w) as client:
                await client.initialize()
                async def call(name, args):
                    response = await client.call_tool(name, args)
                    text = '\n'.join(c.text for c in response.content if c.type == 'text')
                    checks.append(dict(tool=name, isError=response.isError, result=text))
                    print(name, text, flush=True)
                    (OUT / 'report.json').write_text(json.dumps(checks, ensure_ascii=False, indent=2), encoding='utf-8')
                    assert not response.isError, (name, text)
                    return json.loads(text)
                project = await call('create_project', {'projectName': f'ipc_repair_validation_{time.time_ns()}'})
                assert project['kicad']['running'] and project['kicad']['ipc_ready']
                state = await call('get_backend_state', {})
                if not state['ipc_connected'] or state['backend'] != 'ipc':
                    await call('check_kicad_ui', {})
                    raise AssertionError('Live IPC is unavailable; see report.json and launch log')
                await call('ipc_add_text', {'text': 'IPC REPAIR VERIFIED', 'x': 30, 'y': 30, 'layer': 'F.SilkS', 'size': 1.5})
                await call('ipc_save_board', {})
                disk = Path(project['project']['boardPath']).read_text(encoding='utf-8')
                assert 'IPC REPAIR VERIFIED' in disk
                print('PASS: live IPC board identity, editing, saving and disk readback')

asyncio.run(main())
