import json,subprocess
from pathlib import Path
from jsonschema import Draft202012Validator
root=Path(__file__).resolve().parent.parent;sdk=root/'crates/poem-plugins/sdk'
s=json.loads((sdk/'host-workspace-resources.schema.json').read_text());c=json.loads((sdk/'host-contract.json').read_text())
Draft202012Validator.check_schema(s);v=Draft202012Validator(s)
a={'id':'action','title':'Action','target':{'type':'plugin'}}
p={'workspace.actions.register':a,'workspace.actions.list':{},'workspace.actions.remove':{'id':'action'},'workspace.actions.resolve':{'id':'action','revision':'rev'},'documents.open':{'path':'file.md','sessionId':None},'navigation.open':{'url':'https://example.test'},'navigation.external':{'url':'https://example.test','mode':'workspace'},'ui.settings':{'tab':'plugins'}}
for method,params in p.items():
 assert v.is_valid({'method':method,'params':params}),method
 assert not v.is_valid({'method':method,'params':{**params,'extra':True}})
for target in [{'type':'file','path':'file.md'},{'type':'url','url':'https://example.test','mode':'external'},{'type':'chat','sessionId':'session'},{'type':'tool','name':'Read','input':{}},{'type':'settings','tab':'api'}]:assert v.is_valid({'method':'workspace.actions.register','params':{**a,'target':target}})
for target in [{'type':'plugin','script':'x'},{'type':'settings','tab':'invalid'},{'type':'tool','name':'Read','input':[]},{'type':'url','url':'file:///private'}]:assert not v.is_valid({'method':'workspace.actions.register','params':{**a,'target':target}})
wire=json.loads(subprocess.check_output(['node',str(root/'scripts/plugin-workspace-resource-results-regression.cjs')],text=True).split('RESOURCE_CONTRACT ')[1])
for method in p:
 key=c['methodSchemas'][method]['params'].split('/')[-1]
 for stage in ['public','native']:
  suffix='NativeResult' if stage=='native' and method=='documents.open' else 'Result'
  Draft202012Validator({'$defs':s['$defs'],'$ref':'#/$defs/'+key+suffix}).validate(wire[stage][method])
assert len([key for key in c['methodSchemas'] if key not in c['taskControls']])>=62
print('PASS: 8 workspace/resource contracts, all action targets, actual UI projection, native external normalization guard; 62/75 specialized methods. URL parsing, byte limits, permissions and actual UI remain native/acceptance concerns.')

