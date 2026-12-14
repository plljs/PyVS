from pathlib import Path
import os,subprocess,json,datetime
root=Path(__file__).resolve().parents[1]
base=root/'artifacts'/('storage-cli-fixture-'+datetime.datetime.now().strftime('%H%M%S'));workspace=base/'workspace';workspace.mkdir(parents=True)
tmp=base/'temp';tmp.mkdir();env={**os.environ,'POEM_CONFIG_DIR':str(base/'config'),'TEMP':str(tmp),'TMP':str(tmp)};env.pop('POEM_CODE_PLUGIN_CACHE_DIR',None)
def run(*args,ok=True):
 p=subprocess.run([str(root/'target/release/poem-cli.exe'),*args],cwd=workspace,env=env,capture_output=True,encoding='utf-8')
 assert (p.returncode==0)==ok,(args,p.stdout,p.stderr)
 return json.loads(p.stdout) if ok else p.stderr
status=run('cache-status');assert len(status['entries'])==8,status
for item in status['entries']:
 category=item['category'];source=Path(item['source']);payload=bytes(range(256))*3
 (source/'sentinel.bin').write_bytes(payload);target=base/'custom'/category
 report=run('storage-move',category,str(target));entry=report['entries'][0]
 assert Path(entry['destination']).resolve()==target.resolve()
 assert (source/'sentinel.bin').read_bytes()==payload==(target/'sentinel.bin').read_bytes()
 assert (Path(entry['backup'])/'sentinel.bin').read_bytes()==payload
 (source/'legacy-write.txt').write_text(category)
 assert (target/'legacy-write.txt').read_text()==category
 again=run('cache-status');actual=next(x for x in again['entries'] if x['category']==category)
 assert Path(actual['actual']).resolve()==target.resolve(),actual
run('storage-move','workspace-state',str(base/'second-state'))
run('storage-move','workspace-state',str(base/'second-state'))
occupied=base/'occupied';occupied.mkdir();(occupied/'sentinel.bin').write_text('conflicting contents')
run('storage-move','workspace-cache',str(occupied),ok=False)
run('storage-move','workspace-cache',str(base/'custom/global-cache'),ok=False)
run('storage-move','unknown',str(base/'unknown'),ok=False)
run('storage-move','workspace-cache','relative',ok=False)
assert len(json.loads((base/'config/storage-location.json').read_text())['directoryOverrides'])>=8
# A different TEMP must not reset the MCP cache registration.
new_temp=base/'different-temp';new_temp.mkdir();env['TEMP']=str(new_temp);env['TMP']=str(new_temp)
changed=run('cache-status');mcp=next(x for x in changed['entries'] if x['category']=='mcp-cache')
assert Path(mcp['actual']).resolve()==(base/'custom/mcp-cache').resolve(),mcp
run('storage-move','mcp-cache',str(base/'second-mcp'))
assert (base/'second-mcp/sentinel.bin').read_bytes()==bytes(range(256))*3
# Missing workspace compatibility links are reconstructed from persistent registry.
alias=workspace/'.poemai';os.rmdir(alias)
run('cache-status');assert (alias/'sentinel.bin').is_file()
# An idle independent app server still owns the workspace lifetime lease.
import threading,queue
engine=subprocess.Popen([str(root/'target/release/poem-app-server.exe'),str(workspace)],cwd=workspace,env=env,stdin=subprocess.PIPE,stdout=subprocess.PIPE,stderr=subprocess.PIPE,text=True,encoding='utf-8')
try:
 engine.stdin.write(json.dumps({'jsonrpc':'2.0','id':1,'method':'initialize','params':{}})+'\n');engine.stdin.flush()
 replies=queue.Queue();threading.Thread(target=lambda:replies.put(engine.stdout.readline()),daemon=True).start()
 reply=json.loads(replies.get(timeout=10));assert reply.get('id')==1,reply
 refused=base/'active-server-target'
 run('storage-move','workspace-state',str(refused),ok=False)
 assert not refused.exists()
finally:
 engine.terminate();engine.wait(timeout=10)
print('PASS: eight category migrations, byte verification, legacy access, restart persistence, repeat moves and invalid-target rejection')

