import asyncio,os,time,json
from pathlib import Path
from mcp import ClientSession,StdioServerParameters
from mcp.client.stdio import stdio_client
REPO=Path(__file__).resolve().parents[1]
ROOT=Path(os.environ.get('POEM_TEST_RESOURCE_ROOT',str(REPO/'crates/poem-gui/resources')))
async def check(name,python,script,extra):
 env={**os.environ,'PYTHONUTF8':'1','PYTHONIOENCODING':'utf-8','POEMAI_BUNDLE_ROOT':str(ROOT),**extra}
 start=time.monotonic()
 async with asyncio.timeout(30):
  async with stdio_client(StdioServerParameters(command=str(python),args=['-u',str(script)],env=env)) as (reader,writer):
   async with ClientSession(reader,writer) as session:
    await session.initialize();tools=await session.list_tools();await session.send_ping()
    result={'server':name,'tools':len(tools.tools),'seconds':round(time.monotonic()-start,2)};print(json.dumps(result),flush=True)
    assert tools.tools
 return result
async def main():
 results=[]
 for name,python,script,extra in [('KiCad',ROOT/'kicad/Python311/python.exe',ROOT/'mcp/kicad/python/kicad_interface.py',{'POEMAI_KICAD_ROOT':str(ROOT/'kicad'),'POEMAI_KICAD_BIN':str(ROOT/'kicad/bin'),'POEMAI_KICAD_SITE_PACKAGES':str(ROOT/'kicad/bin/Lib/site-packages'),'PYTHONPATH':os.pathsep.join(map(str,[ROOT/'kicad/bin/Lib/site-packages',ROOT/'kicad/bin',ROOT/'mcp/kicad/python'])),'KICAD_BACKEND':'ipc','KICAD_DEFER_IPC_CONNECT':'true','KICAD_AUTO_LAUNCH':'false'}),('CAD',ROOT/'python/python.exe',ROOT/'mcp/cad-mcp/src/server.py',{})]:
  results.append(await check(name,python,script,extra))
 (REPO/'artifacts/mcp-startup-handshake.json').write_text(json.dumps(results,indent=2),encoding='utf-8')
asyncio.run(main())
