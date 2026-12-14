"""Eight contribution contracts and actual UI projection; no WebView acceptance."""
import json,subprocess
from pathlib import Path
from jsonschema import Draft202012Validator
root=Path(__file__).resolve().parent.parent
sdk=root/'crates/poem-plugins/sdk'
schema=json.loads((sdk/'host-contributions.schema.json').read_text())
contract=json.loads((sdk/'host-contract.json').read_text())
Draft202012Validator.check_schema(schema)
v=Draft202012Validator(schema)
wire=json.loads(subprocess.check_output(['node',str(root/'scripts/plugin-contribution-results-regression.cjs')],text=True).split('CONTRIBUTION_CONTRACT ')[1])
for method,data in wire['native'].items():
 name=contract['methodSchemas'][method]['params'].split('/')[-1]
 params={'sessionId':'session'}
 op=method.split('.')[-1]
 if op!='list':params['id']='panel'
 if op in ['create','rename','upsert']:params['title']='Panel'
 if op=='create':params['html']='<p>Panel</p>'
 if op=='upsert':params.update(body='Body',html=None,panelId=None)
 assert v.is_valid({'method':method,'params':params}),method
 assert not v.is_valid({'method':method,'params':{**params,'extra':True}})
 assert not v.is_valid({'method':method,'params':{**params,'sessionId':' '}})
 for stage,suffix in [('native','NativeResult'),('public','Result')]:
  Draft202012Validator({'$defs':schema['$defs'],'$ref':'#/$defs/'+name+suffix}).validate(wire[stage][method])
assert not v.is_valid({'method':'chat.cards.upsert','params':{'sessionId':'session','id':'bad\n','title':'Title','body':'Body'}})
assert not v.is_valid({'method':'chat.cards.upsert','params':{'sessionId':'session','id':'card','title':'Title','body':'Body','html':42}})
print('PASS: eight contribution envelopes, nullable card inputs, strict fields, native/public result stages and actual UI projection.')
