"""Offline contract probe: real bridge process, owned mock agents, no accounts/network APIs."""
import json, pathlib, queue, subprocess, sys, tempfile, threading
ROOT=pathlib.Path(__file__).resolve().parents[1]
HOST=ROOT/'target/release'/('poem-engine-host.exe' if sys.platform=='win32' else 'poem-engine-host')
MOCK=ROOT/'crates/poem-agent-bridge/tests/mock_stdio.py'
def exercise(engine,elicitation):
 with tempfile.TemporaryDirectory(prefix='poem bridge 中文 ') as tmp:
  package=pathlib.Path(tmp)/'package'
  subprocess.run([str(HOST),'migrate',engine,str(package)],check=True,capture_output=True)
  config=json.loads((package/'engine.json').read_text());config.update(command=sys.executable,args=[str(MOCK),engine],requestTimeoutMs=3000,runTimeoutMs=10000)
  (package/'engine.json').write_text(json.dumps(config),encoding='utf-8')
  p=subprocess.Popen([str(HOST),'serve','--config',str(package/'engine.json')],stdin=subprocess.PIPE,stdout=subprocess.PIPE,stderr=subprocess.PIPE,text=True,encoding='utf-8')
  messages=queue.Queue()
  def reader():
   for line in p.stdout:messages.put(json.loads(line))
  threading.Thread(target=reader,daemon=True).start()
  def send(v):p.stdin.write(json.dumps(v)+'\n');p.stdin.flush()
  def receive():return messages.get(timeout=15)
  try:
   send({'id':1,'method':'initialize','params':{'capabilities':{'elicitation':{}} if elicitation else {}}});assert receive()['result']['serverInfo']['name']=='poem-engine-host'
   send({'id':2,'method':'tools/list'});assert len(receive()['result']['tools'])==3
   assert not (package/'.bridge-journals').exists(), 'inspection must not launch a runtime or write history'
   send({'id':3,'method':'tools/call','params':{'name':'agent_run','arguments':{'prompt':'test'},'_meta':{'progressToken':'probe'}}})
   saw_approval=False;progress=[]
   while True:
    r=receive()
    if r.get('method')=='elicitation/create':
     saw_approval=True;send({'id':r['id'],'result':{'action':'accept','content':{'decision':'deny'}}});continue
    if r.get('method')=='notifications/progress':progress.append(json.loads(r['params']['message']));continue
    if r.get('id')==3:break
   assert not r['result']['isError'],r
   result=json.loads(r['result']['content'][0]['text']);assert result['terminal']['status']=='completed',result
   assert saw_approval==(engine=='codex' and elicitation)
   assert any(e['kind']=='finished' for e in progress)
   send({'id':4,'method':'tools/call','params':{'name':'agent_history','arguments':{'bridgeId':result['bridgeId'],'after':1,'limit':2}}});page=json.loads(receive()['result']['content'][0]['text']);assert len(page)==2 and page[0]['sequence']==2
   assert pathlib.Path(result['journal']).is_file()
   if engine=='dsh':
    probe=ROOT/'target/debug/examples'/('agent_bridge_probe.exe' if sys.platform=='win32' else 'agent_bridge_probe')
    if probe.exists():subprocess.run([str(probe),str(package)],check=True,timeout=30)
   return {'engine':engine,'elicitation':elicitation,'events':len(result['events']),'result':'passed'}
  finally:
   p.stdin.close()
   try:p.wait(timeout=5)
   except subprocess.TimeoutExpired:p.kill();p.wait()
if __name__=='__main__':
 results=[exercise('codex',True),exercise('codex',False),exercise('dsh',False)]
 artifact=ROOT/'artifacts/agent-bridge-smoke-20261008.json';artifact.write_text(json.dumps(results,indent=2),encoding='utf-8');print(json.dumps(results,indent=2))
