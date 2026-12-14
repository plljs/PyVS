"""Migration wire shapes; native authorization/state/byte budgets are separate."""
import json
from pathlib import Path
from jsonschema import Draft202012Validator
sdk=Path(__file__).resolve().parent.parent/'crates/poem-plugins/sdk'
schema=json.loads((sdk/'host-migrations.schema.json').read_text(encoding='utf-8'))
contract=json.loads((sdk/'host-contract.json').read_text(encoding='utf-8'))
Draft202012Validator.check_schema(schema)
v=Draft202012Validator(schema)
def valid(name,params):return v.is_valid({'method':'storage.migrations.'+name,'params':params})
preview={'revision':'r','pending':False,'backup_available':True,'keys':['draft'],'from_version':0,'to_version':1,'journal_id':None}
for name in ['status','preview']:
 assert valid(name,{})
 assert not valid(name,{'keys':[]})
assert valid('snapshot',{'keys':[]})
for keys in [['draft','draft'],[' __host_pages'],['__host_pages'],['x']*65]:assert not valid('snapshot',{'keys':keys})
request={'expectedRevision':'r','fromVersion':0,'toVersion':1,'changes':[]}
for change in [{'key':'draft','value':None},{'key':'draft','remove':True}]:assert valid('commit',dict(request,changes=[change]))
for change in [{'key':'draft'},{'key':'draft','remove':True,'value':None},{'key':'draft','value':1,'extra':True}]:assert not valid('commit',dict(request,changes=[change]))
for name in ['recover','restoreBackup','releaseBackup']:
 assert valid(name,{'preview':preview,'confirm':True})
 assert valid(name,{'preview':{k:x for k,x in preview.items() if k!='journal_id'},'confirm':True})
 for confirm in [None,False,1,'true']:assert not valid(name,{'preview':preview,'confirm':confirm})
 assert not valid(name,{'preview':dict(preview,unknown=True),'confirm':True})
status={'current_version':1,'target_version':1,'revision':'r','pending':False,'backup_available':True,'migration_required':False}
results={'status':status,'preview':preview,'snapshot':{'status':status,'values':{'draft':{'exists':True,'value':None,'revision':'r'}}},'commit':status,'recover':status,'restoreBackup':status,'releaseBackup':None}
for name,result in results.items():
 assert 'storage.migrations.'+name in contract['methodSchemas']
 validator=Draft202012Validator({'$defs':schema['$defs'],'$ref':'#/$defs/'+name+'Result'})
 validator.validate(result)
 if isinstance(result,dict):assert not validator.is_valid(dict(result,unknown=True))
print('PASS: seven migration request/result schemas, explicit null/removal, strict preview/confirmation and versioned snapshot values; native state/permissions/encoded budgets remain authoritative.')
