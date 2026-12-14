"""Original structured recall oracle, with deterministic graph query responses."""
import ast
import __future__
import concurrent.futures
from concurrent.futures import ThreadPoolExecutor
import hashlib
import json
from pathlib import Path
import random
from types import SimpleNamespace
import uuid
source=Path('C:/Users/ljs/Downloads/MemOS-main/src/memos/memories/textual/tree_text_memory/retrieve/recall.py')
tree=ast.parse(source.read_text(encoding='utf-8'))
node=next(n for n in tree.body if isinstance(n,ast.ClassDef) and n.name=='GraphMemoryRetriever')
node.body=[m for m in node.body if isinstance(m,ast.FunctionDef) and m.name=='_graph_recall']
env=dict(concurrent=concurrent,ContextThreadPoolExecutor=ThreadPoolExecutor,TextualMemoryItem=SimpleNamespace(from_dict=lambda value:SimpleNamespace(**value)))
exec(compile(ast.Module(body=[node],type_ignores=[]),str(source),'exec',flags=__future__.annotations.compiler_flag),env)
rng=random.Random(20261016);cases=[]
for i in range(80):
    nodes=[dict(id=str(uuid.UUID(int=j+1)),memory=f'node-{j}',metadata=dict(key=rng.choice(['flower','travel','other']),tags=rng.choices(['garden','orchid','GARDEN','travel'],k=rng.randrange(5)))) for j in range(6)]
    goal=dict(keys=rng.sample(['flower','travel'],rng.randrange(3)),tags=rng.choices(['garden','orchid','travel'],k=rng.randrange(4)))
    calls=[]
    def by_metadata(filters,**kwargs):
        calls.append(dict(filters=filters,status=kwargs.get('status')))
        return [node['id'] for node in nodes]
    engine=env['GraphMemoryRetriever']();engine.include_embedding=False
    engine.graph_store=SimpleNamespace(get_by_metadata=by_metadata,get_nodes=lambda ids,**kwargs:[node for node in nodes if node['id'] in ids])
    fast=bool(i%2)
    output=engine._graph_recall(SimpleNamespace(**goal),'LongTermMemory','cube',use_fast_graph=fast)
    cases.append(dict(nodes=nodes,goal=goal,fast=fast,calls=calls,expected=[dict(id=item.id,memory=item.memory) for item in output]))
output=Path(__file__).resolve().parents[1]/'crates/poem-memory/tests/fixtures/memos-structured-recall-reference.json'
output.write_text(json.dumps(dict(upstream_sha256=hashlib.sha256(source.read_bytes()).hexdigest(),cases=cases),ensure_ascii=False,indent=2)+'\n',encoding='utf-8')
print(f'{len(cases)} structured recall cases')
