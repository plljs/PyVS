"""Storage wire envelopes; permissions, native UUID parsing and disk isolation are separate."""
import json
from pathlib import Path
from jsonschema import Draft202012Validator
sdk=Path(__file__).resolve().parent.parent/'crates/poem-plugins/sdk'
schema=json.loads((sdk/'host-storage.schema.json').read_text(encoding='utf-8'))
Draft202012Validator.check_schema(schema)
validator=Draft202012Validator(schema)
def valid(method,params):return validator.is_valid({'method':'storage.'+method,'params':params})
for method in ['get','readVersioned','remove']:
 assert valid(method,{'key':'draft.v1'})
 assert not valid(method,{'key':'draft','value':None})
for key in ['', '__host_pages',' __host_pages','\t__host_pages\n','draft ','../draft','中文','x'*101]:
 for method in ['get','readVersioned','remove','set','compareAndSet']:
  params={'key':key}
  if method=='set':params['value']=None
  if method=='compareAndSet':params.update(expectedRevision='initial',value=None)
  assert not valid(method,params),(method,key)
for value in [None,True,1,'',[1,2],{'nested':None}]:
 assert valid('set',{'key':'draft','value':value})
 assert valid('compareAndSet',{'key':'draft','expectedRevision':'initial','value':value})
assert valid('compareAndSet',{'key':'draft','expectedRevision':'initial','remove':True})
for params in [{'key':'draft','expectedRevision':'initial'}, {'key':'draft','expectedRevision':'initial','remove':True,'value':None}, {'key':'draft','expectedRevision':'initial','remove':1,'value':None}]:
 assert not valid('compareAndSet',params)
assert not valid('set',{'key':'draft'})
for name,value in [('get',None),('set',None),('remove',None),('readVersioned',{'value':None,'exists':True,'revision':'initial'}),('compareAndSet',{'applied':False,'exists':True,'revision':'initial'})]:
 Draft202012Validator({'$defs':schema['$defs'],'$ref':'#/$defs/'+name+'Result'}).validate(value)
print('PASS: five storage contracts, reserved aliases, null vs absent and CAS remove/value exclusivity; native budgets, UUID parsing and permissions remain authoritative.')
