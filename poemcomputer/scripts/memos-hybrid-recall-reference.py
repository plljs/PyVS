"""Run the upstream hybrid orchestration with deterministic branch providers."""
import ast
import __future__
from concurrent.futures import ThreadPoolExecutor
import hashlib
import json
from pathlib import Path
import random
import uuid
from types import SimpleNamespace

source=Path('C:/Users/ljs/Downloads/MemOS-main/src/memos/memories/textual/tree_text_memory/retrieve/recall.py')
tree=ast.parse(source.read_text(encoding='utf-8'))
node=next(node for node in tree.body if isinstance(node,ast.ClassDef) and node.name=='GraphMemoryRetriever')
node.body=[method for method in node.body if isinstance(method,ast.FunctionDef) and method.name=='retrieve']
env=dict(ContextThreadPoolExecutor=ThreadPoolExecutor,TextualMemoryItem=SimpleNamespace(from_dict=lambda value:SimpleNamespace(**value)))
exec(compile(ast.Module(body=[node],type_ignores=[]),str(source),'exec',flags=__future__.annotations.compiler_flag),env)
rng=random.Random(20261016)
cases=[]
for i in range(80):
    branches={name:[dict(id=str(uuid.UUID(int=rng.randrange(8)+1)),memory=f'{name}-{j}',metadata={}) for j in range(rng.randrange(7))] for name in ['working','graph','vector','bm25','fulltext']}
    engine=env['GraphMemoryRetriever']()
    engine.use_bm25=bool(i%2)
    engine.include_embedding=False
    engine.graph_store=SimpleNamespace(get_all_memory_items=lambda **kwargs:branches['working'])
    for name in ['graph','vector','bm25','fulltext']:
        setattr(engine,'_'+name+'_recall',lambda *args,_name=name,**kwargs:[SimpleNamespace(**item) for item in branches[_name]])
    scope='WorkingMemory' if i%5==0 else 'LongTermMemory'
    top_k=i%4
    fast_graph=bool((i//2)%2)
    output=engine.retrieve('query',SimpleNamespace(keys=['q']),top_k,scope,use_fast_graph=fast_graph)
    cases.append(dict(branches=branches,use_bm25=engine.use_bm25,scope=scope,top_k=top_k,fast_graph=fast_graph,expected=[vars(item) for item in output]))
output=Path(__file__).resolve().parents[1]/'crates/poem-memory/tests/fixtures/memos-hybrid-recall-reference.json'
output.write_text(json.dumps(dict(upstream_sha256=hashlib.sha256(source.read_bytes()).hexdigest(),cases=cases),ensure_ascii=False,indent=2)+'\n',encoding='utf-8')
print(f'{len(cases)} hybrid orchestration cases')
