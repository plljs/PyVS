"""Exercise the advertised Python MCP schema against real portable libraries.

Creates isolated artifacts only; never launches or edits the user's CAD window.
"""
import asyncio
import json
import os
import time
from pathlib import Path
from mcp import ClientSession, StdioServerParameters
from mcp.client.stdio import stdio_client

REPO = Path(__file__).resolve().parents[1]
RES = Path(os.environ.get('POEMAI_TEST_RESOURCES', str(REPO / 'crates/poem-gui/resources')))
OUT = REPO / 'artifacts/kicad-repair-regression'

async def main():
    OUT.mkdir(parents=True, exist_ok=True)
    env = dict(os.environ, PYTHONUTF8='1', PYTHONIOENCODING='utf-8',
               POEMAI_WORKSPACE_ROOT=str(OUT), POEMAI_KICAD_ROOT=str(RES / 'kicad'),
               POEMAI_KICAD_BIN=str(RES / 'kicad/bin'),
               POEMAI_KICAD_SITE_PACKAGES=str(RES / 'kicad/bin/Lib/site-packages'),
               KICAD_BACKEND='swig', KICAD_AUTO_LAUNCH='false', KICAD_SKIP_SYMBOL_WARMUP='1')
    env['PYTHONPATH'] = os.pathsep.join(map(str, [RES / 'kicad/bin/Lib/site-packages', RES / 'kicad/bin', RES / 'mcp/kicad/python']))
    params = StdioServerParameters(command=str(RES / 'kicad/Python311/python.exe'),
                                  args=['-u', str(RES / 'mcp/kicad/python/kicad_interface.py')], env=env, cwd=str(OUT))
    checks = []
    async with stdio_client(params) as (r, w):
        async with ClientSession(r, w) as client:
            await client.initialize()
            tools = {t.name: t for t in (await client.list_tools()).tools}
            assert 'schematicPath' in tools['add_schematic_component'].inputSchema['required']
            assert 'components' in tools['batch_add_components'].inputSchema['required']
            async def call(name, args, failed=False):
                response = await client.call_tool(name, args)
                text = '\n'.join(c.text for c in response.content if c.type == 'text')
                assert bool(response.isError) == failed, (name, text, response.isError)
                checks.append(dict(tool=name, input=args, isError=response.isError, result=text))
                print(name, 'expected error' if failed else 'OK', text[:350], flush=True)
                return json.loads(text) if not failed else text
            project = await call('create_project', {'projectName': f'repair_validation_{time.time_ns()}'})
            schematic = project['project']['schematicPath']
            assert Path(schematic).parent == OUT
            symbols = await call('list_symbol_libraries', {})
            assert symbols['count'] > 0
            libraries = await call('list_libraries', {})
            assert libraries['count'] > 0
            footprints = await call('search_footprints', {'query': 'R_0805_2012Metric', 'library': 'Resistor_SMD'})
            assert footprints['count'] > 0 and footprints['pattern'] == '*R_0805_2012Metric*'
            footprint = await call('place_component', {'reference': 'R1', 'footprint': 'Resistor_SMD:R_0805_2012Metric', 'x': 20, 'y': 25})
            await call('save_project', {})
            board_text = Path(project['project']['boardPath']).read_text(encoding='utf-8')
            assert 'R_0805_2012Metric' in board_text and '(at 20 25' in board_text
            placed = await call('add_schematic_component', {'schematicPath': schematic, 'reference': 'J1',
                                 'symbol': 'Connector:USB_C_Receptacle_USB2.0_16P', 'value': 'USB-C', 'x': 88.9, 'y': 88.9})
            assert placed['symbol_source'].startswith('Connector:USB_C')
            batch = await call('batch_add_components', {'schematicPath': schematic,
                                'auto_position_fields': False, 'components': [
                                    {'symbol': 'Device:R', 'reference': 'R1', 'value': '56k', 'x': 127, 'y': 127},
                                    {'symbol': 'Device:R', 'reference': 'R2', 'value': '56k', 'position': {'x': 139.7, 'y': 127}}]})
            assert batch['added_count'] == 2
            disk = Path(schematic).read_text(encoding='utf-8')
            assert all(s in disk for s in ['USB_C_Receptacle_USB2.0_16P', '"R1"', '"R2"', '(at 127 127', '(at 139.7 127'])
            await call('add_schematic_component', {'schematicPath': schematic, 'reference': 'X1',
                       'symbol': 'Device:DOES_NOT_EXIST', 'x': 100, 'y': 100}, failed=True)
            await call('batch_add_components', {'schematicPath': schematic, 'components': [
                       {'symbol': 'Device:DOES_NOT_EXIST', 'reference': 'X1'}]}, failed=True)
    (OUT / 'report.json').write_text(json.dumps(checks, ensure_ascii=False, indent=2), encoding='utf-8')
    print('PASS: portable library discovery, workspace directory, actual symbol placement, disk readback, MCP error flags')

asyncio.run(main())
