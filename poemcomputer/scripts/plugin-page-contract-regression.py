"""Page envelopes and actual frontend projection outputs; not WebView rendering."""
import json,subprocess
from pathlib import Path
from jsonschema import Draft202012Validator
root=Path(__file__).resolve().parent.parent
schema=json.loads((root/'crates/poem-plugins/sdk/host-pages.schema.json').read_text(encoding='utf-8'))
Draft202012Validator.check_schema(schema)
v=Draft202012Validator(schema)
def valid(method,params):return v.is_valid({'method':'pages.'+method,'params':params})
assert valid('list',{}) and not valid('list',{'id':'page'})
assert valid('create',{'id':'page','title':'界'*100,'html':'<p>Hi</p>'})
for params in [{'id':'page','title':' '*4,'html':'x'},{'id':'../page','title':'Title','html':'x'},{'id':'page','title':'界'*101,'html':'x'},{'id':'page','title':'Title','html':'x','unknown':True}]:assert not valid('create',params)
assert schema['$defs']['create']['properties']['html']['maxLength']==512*1024
for method in ['open','remove']:
 assert valid(method,{'id':'page'})
 assert not valid(method,{'id':'page\n'})
 assert not valid(method,{'id':'page','title':'unexpected'})
output=subprocess.check_output(['node',str(root/'scripts/plugin-page-results-regression.cjs'),'--emit-contract'],text=True,encoding='utf-8')
wire=json.loads(next(line.removeprefix('PUBLIC_PAGE_CONTRACT ') for line in output.splitlines() if line.startswith('PUBLIC_PAGE_CONTRACT ')))
for method in ['list','create','open','remove']:
 for stage,suffix in [('public','Result'),('native','NativeResult')]:
  Draft202012Validator({'$defs':schema['$defs'],'$ref':'#/$defs/'+method+suffix}).validate(wire[stage][method])
summary=Draft202012Validator({'$defs':schema['$defs'],'$ref':'#/$defs/createResult'})
assert not summary.is_valid(wire['native']['create'])
print('PASS: four page contracts, native/public result stages and actual frontend projection fixtures; native byte/combined quotas and permissions remain authoritative.')
