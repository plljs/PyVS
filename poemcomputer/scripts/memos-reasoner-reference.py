"""Run the actual upstream MemoryReasoner with deterministic model responses."""
import ast
import __future__
import hashlib
import json
import re
from pathlib import Path
from string import Template
from types import SimpleNamespace
root=Path(__file__).resolve().parents[1]
base=Path('C:/Users/ljs/Downloads/MemOS-main/src/memos/memories/textual/tree_text_memory/retrieve')
source=base/'reasoner.py'
tree=ast.parse(source.read_text(encoding='utf-8'))
cls=next(n for n in tree.body if isinstance(n,ast.ClassDef))
prompts=ast.parse((base/'utils.py').read_text(encoding='utf-8'))
prompt=next(ast.literal_eval(n.value) for n in prompts.body if isinstance(n,ast.Assign) and any(isinstance(t,ast.Name) and t.id=='REASON_PROMPT' for t in n.targets))
(root/'crates/poem-memory/src/data/memos-reason-prompt.txt').write_text(prompt,encoding='utf-8')
env=dict(json=json,re=re,Template=Template,REASON_PROMPT=prompt)
exec(compile(ast.Module(body=[cls],type_ignores=[]),str(source),'exec',flags=__future__.annotations.compiler_flag),env)
ids=[f'00000000-0000-4000-8000-{i:012d}' for i in range(1,4)]
nodes=[SimpleNamespace(id=id,memory=f'memory {i}',metadata=SimpleNamespace(key=None if i==1 else 'key')) for i,id in enumerate(ids)]
responses=[json.dumps({'selected_ids':[ids[2],ids[0],ids[0],'missing']}),json.dumps({'selected_ids':[]}),f'choose {ids[1]} and {ids[0]}',f'```json\n{{"selected_ids":["{ids[2]}"]}}\n```','invalid',json.dumps({'other':ids[0]})]
cases=[]
for response in responses:
    prompts=[]
    def generate(messages): prompts.append(messages[0]['content']); return response
    selected=env['MemoryReasoner'](SimpleNamespace(generate=generate)).reason('query $task',nodes,None)
    cases.append(dict(response=response,prompt=prompts[0],expected=[n.id for n in selected]))
output=root/'crates/poem-memory/tests/fixtures/memos-reasoner-reference.json'
output.write_text(json.dumps(dict(upstream_sha256=hashlib.sha256(source.read_bytes()).hexdigest(),nodes=[dict(id=n.id,memory=n.memory,metadata={'key':n.metadata.key}) for n in nodes],cases=cases),ensure_ascii=False,indent=2)+'\n',encoding='utf-8')
print(f'{len(cases)} upstream reasoner cases')
