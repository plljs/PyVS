"""Extension wire shapes; native permission, filesystem and GUI acceptance are separate."""
import json,re
from pathlib import Path
from jsonschema import Draft202012Validator
from referencing import Registry,Resource
root=Path(__file__).resolve().parent.parent;sdk=root/'crates/poem-plugins/sdk'
docs={p.name:json.loads(p.read_text(encoding='utf-8')) for p in sdk.glob('host-*.schema.json')};s=docs['host-extensions.schema.json'];c=json.loads((sdk/'host-contract.json').read_text(encoding='utf-8'))
registry=Registry().with_resources((k,Resource.from_contents(v)) for k,v in docs.items())
Draft202012Validator.check_schema(s)
validators=[Draft202012Validator(s,registry=registry),Draft202012Validator(docs['host-call.schema.json'],registry=registry)]
params={'extensions.list':{},'skills.list':{},'agents.list':{},'skills.load':{'id':'skill'},'extensions.install':{'source':'plugin.pvix'},'extensions.remove':{'kind':'plugin','id':'plugin'},'extensions.enable':{'kind':'mcp','id':'server','enabled':False}}
for prefix in ['skills','mcp']:
 params[prefix+'.install']={'source':'component','id':'component'};params[prefix+'.remove']={'id':'component'};params[prefix+'.enable']={'id':'component','enabled':True}
for method,value in params.items():
 for v in validators:
  assert v.is_valid({'method':method,'params':value}),method
  assert not v.is_valid({'method':method,'params':{**value,'unknown':True}})
for method in ['extensions.enable','skills.enable','mcp.enable']:
 for v in validators:assert not v.is_valid({'method':method,'params':{**params[method],'enabled':'yes'}})
# Source DTO changes fail the fixture instead of silently retaining old schema.
config=(root/'crates/poem-gui/src/commands/config.rs').read_text(encoding='utf-8')
for name,fields in [('Skill',['id','name','description','enabled','source','source_file']),('AgentConfig',['id','name','model','system_prompt','enabled'])]:
 body=re.search(r'pub struct '+name+r'\s*\{(.*?)\n\}',config,re.S)[1]
 assert re.findall(r'pub\s+(\w+)\s*:',body)==fields
 assert 'skip_serializing' not in body
native=(root/'crates/poem-gui/src/commands/plugin_host.rs').read_text(encoding='utf-8')
for alias,canonical in [('install','extensions.install'),('remove','extensions.remove'),('enable','extensions.enable')]:
 assert f'"skills.{alias}" | "mcp.{alias}" => "{canonical}"' in native
assert 'params["kind"] = json!(if method.starts_with("skills.") { "skill" } else { "mcp" });' in native
assert 'Ok(json!({"removed":id,"backup":backup}))' in native
assert 'json!({"result":config::manage_plugin(' in native
extension={'preflight':{'ready':True,'checks':[{'code':'host','status':'pass','message':'OK','remediation':None}]},'id':'p','name':'Plugin','description':'','kind':'plugin','origin':'third_party','version':None,'enabled':True,'toggleSupported':True,'manageSupported':True,'runtimeId':'p','source':None,'detail':None,'tags':[],'categories':[],'status':'enabled','children':[],'capabilities':[],'ui':None,'iconUrl':None,'iconCustomized':False}
skill={'id':'s','name':'Skill','description':'','enabled':True,'source':None,'source_file':None}
agent={'id':'a','name':'Agent','model':'m','system_prompt':'Prompt','enabled':True}
install={'result':'installed','packageId':'p','ownerPackageId':'p','package':extension,'applyBoundary':'next_query'}
results={'extensions.list':{'items':[extension],'diagnostics':[]},'skills.list':[skill],'agents.list':[agent],'skills.load':{'id':'s','content':'Skill','source':None}}
for method in params:
 if method.endswith('.install'):results[method]=install
 if method.endswith('.remove'):results[method]={'result':'removed'} if method.startswith('extensions') else {'removed':'component','backup':'component.backup'}
 if method.endswith('.enable'):results[method]=None
for method,value in results.items():
 key=c['methodSchemas'][method]['result'].split('/')[-1]
 Draft202012Validator({'$defs':s['$defs'],'$ref':'#/$defs/'+key}).validate(value)
assert len([key for key in c['methodSchemas'] if key not in c['taskControls']])==75
print('PASS: 13 supported SDK contracts, alias/native DTO/result guards, nullable fields and result variants; 75/75 business methods described. Native permission/filesystem rules and actual GUI remain separate acceptance concerns.')

