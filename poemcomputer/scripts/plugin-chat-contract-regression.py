"""Chat business envelopes and serialized DTO shapes; no UI authorization claim."""
import json
from pathlib import Path
from jsonschema import Draft202012Validator
from referencing import Registry, Resource
sdk=Path(__file__).resolve().parent.parent/'crates/poem-plugins/sdk'
documents={p.name:json.loads(p.read_text(encoding='utf-8')) for p in sdk.glob('host-*.schema.json')}
registry=Registry().with_resources((name,Resource.from_contents(doc)) for name,doc in documents.items())
schema=documents['host-chat.schema.json']
Draft202012Validator.check_schema(schema)
validators=[Draft202012Validator(schema,registry=registry),Draft202012Validator(documents['host-call.schema.json'],registry=registry)]
def check(method,params,valid=True):
 for validator in validators:
  assert validator.is_valid({'method':method,'params':params})==valid,(method,params)
for method in ['chat.list','workspace.current']:
 check(method,{})
 check(method,{'sessionId':'other'},False)
for method in ['chat.get','chat.messages','chat.cancel','chat.delete','chat.copy','chat.exportMarkdown','workspace.open']:
 check(method,{'sessionId':'session'})
 for params in [{},{'sessionId':None},{'sessionId':42},{'sessionId':'session','workspace':'other'}]:check(method,params,False)
for title in [None,'标题'*100]:check('chat.create',{'title':title})
check('chat.create',{})
check('chat.rename',{'sessionId':'session','title':'Title'})
check('chat.rename',{'sessionId':'session','title':None},False)
check('chat.create',{'title':'x'*201},False)
check('chat.send',{'sessionId':'session','prompt':'Hello','model':'model','apiProfileId':'profile'})
for key in ['model','apiProfileId','prompt','sessionId']:
 for value in [None,True,42,'','x'*1000001]:
  params={'sessionId':'session','prompt':'Hello',key:value}
  check('chat.send',params,False)
for validator in validators:
 for method in ['chat.list','chat.create','workspace.current']:validator.validate({'method':method})
session={'id':'s','title':'Title','created_at':'now','updated_at':'now','agent':None,'status':'idle','message_count':1,'working_directory':None}
tool={'tool_use_id':None,'tool_name':'Read','result':{'content':'Read result'},'success':True,'error':None,'status':None,'input':None,'progress':[]}
message={'id':'m','role':'assistant','content':'Hello','timestamp':1,'status':'completed','thinking':None,'process_items':[{'type':'text','text':'Hello'},{'type':'tool','tool':tool}],'tool_use':tool,'tool_uses':[tool]}
results={'list':[session],'create':session,'get':session,'messages':[message],'rename':None,'cancel':None,'delete':None,'copy':{'markdown':'# Chat'},'exportMarkdown':{'markdown':'# Chat'},'send':{'content':'Hello','sessionId':'s','status':'completed'},'current':{'directory':'D:/work','sessionId':None},'open':{'id':'s'}}
for name,value in results.items():Draft202012Validator({'$defs':schema['$defs'],'$ref':'#/$defs/'+name+'Result'}).validate(value)
bad=dict(session);bad.pop('agent')
assert not Draft202012Validator(schema['$defs']['session']).is_valid(bad)
assert not Draft202012Validator(schema['$defs']['openResult']).is_valid(None)
print('PASS: 12 chat/workspace contracts, host-call refs, default envelopes, nullable DTO fields, process/tool message variants and actual open-result shape. Native byte/trim/ownership/permission checks remain authoritative.')
