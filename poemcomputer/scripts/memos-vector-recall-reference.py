"""Execute original vector recall with deterministic graph store responses."""
import ast
import __future__
import concurrent.futures
from concurrent.futures import ThreadPoolExecutor
from copy import deepcopy
import hashlib
import json
from pathlib import Path
import random
from types import SimpleNamespace
import uuid

source=Path('C:/Users/ljs/Downloads/MemOS-main/src/memos/memories/textual/tree_text_memory/retrieve/recall.py')
tree=ast.parse(source.read_text(encoding='utf-8'))
node=next(n for n in tree.body if isinstance(n,ast.ClassDef) and n.name=='GraphMemoryRetriever')
node.body=[m for m in node.body if isinstance(m,ast.FunctionDef) and m.name in ['_vector_recall','_memory_item_from_vector_hit']]
env=dict(ContextThreadPoolExecutor=ThreadPoolExecutor,concurrent=concurrent,TextualMemoryItem=SimpleNamespace(from_dict=lambda value:SimpleNamespace(**value)),logger=SimpleNamespace(warning=lambda *args:None),_POLARDB_LIGHTWEIGHT_SEARCH_ENV='test',_LIGHTWEIGHT_VECTOR_RETURN_FIELDS=['memory','memory_type'])
exec(compile(ast.Module(body=[node],type_ignores=[]),str(source),'exec',flags=__future__.annotations.compiler_flag),env)
rng=random.Random(20261016)
cases=[]
for iteration in range(60):
    light=bool(iteration%2)
    preferred=bool((iteration//2)%2)
    vectors=[[float(i)] for i in range(iteration%4)]
    hits={}
    for i in range(4):
        for priority in [False,True]:
            values=[]
            for j in range(4):
                identifier=str(uuid.UUID(int=rng.randrange(6)+1))
                values.append(dict(id='"'+identifier+'"' if j%2 else identifier,score=rng.random(),memory=f'hit-{i}-{priority}-{j}',memory_type='LongTermMemory'))
            hits[f'{i}:{int(priority)}']=values
    ids=[str(uuid.UUID(int=i+1)) for i in range(6)]
    nodes=[dict(id=id,memory='node-'+id,metadata={}) for id in reversed(ids) if rng.random()>.25]
    if iteration%5==0:
        for values in hits.values():
            for value in values:value.pop('memory_type')
    store=SimpleNamespace(supports_lightweight_vector_search=True,search_by_embedding=lambda vector,search_filter=None,**kwargs:deepcopy(hits[f'{int(vector[0])}:{int(bool(search_filter))}']),get_nodes=lambda *args,**kwargs:deepcopy(nodes))
    engine=env['GraphMemoryRetriever']();engine.graph_store=store;engine.include_embedding=False
    env['_env_flag_enabled']=lambda name:light
    output=engine._vector_recall(vectors,'LongTermMemory',top_k=3,max_num=2,search_priority={'user_id':'u'} if preferred else None)
    cases.append(dict(lightweight=light,preferred=preferred,vectors=vectors,hits=hits,nodes=nodes,expected=[dict(id=item.id,memory=item.memory,score=item.metadata['relativity']) for item in output]))
tree=ast.parse(source.read_text(encoding='utf-8'))
node=next(n for n in tree.body if isinstance(n,ast.ClassDef) and n.name=='GraphMemoryRetriever')
node.body=[m for m in node.body if isinstance(m,ast.FunctionDef) and m.name=='_fulltext_recall']
env['logger']=SimpleNamespace(info=lambda *args:None)
exec(compile(ast.Module(body=[node],type_ignores=[]),str(source),'exec',flags=__future__.annotations.compiler_flag),env)
fulltext=[]
for iteration in range(60):
    words=[f'word-{i}' for i in range(iteration%8)]
    hits=[dict(id=('"' if j%2 else '')+str(uuid.UUID(int=rng.randrange(6)+1))+('"' if j%2 else ''),score=rng.random()) for j in range(iteration%9)]
    nodes=[dict(id=str(uuid.UUID(int=j+1)),memory=f'original-{j}',metadata={}) for j in reversed(range(6)) if rng.random()>.25]
    engine=env['GraphMemoryRetriever']();engine.include_embedding=False
    engine.graph_store=SimpleNamespace(search_by_fulltext=lambda **kwargs:deepcopy(hits),get_nodes=lambda *args,**kwargs:deepcopy(nodes))
    result=engine._fulltext_recall(words,'LongTermMemory',top_k=3,max_num=1,user_name='cube',search_filter={'user_id':'u'},search_priority={'session_id':'s'})
    fulltext.append(dict(words=words,hits=hits,nodes=nodes,expected=[dict(id=item.id,memory=item.memory,score=item.metadata['relativity']) for item in result]))
output=Path(__file__).resolve().parents[1]/'crates/poem-memory/tests/fixtures/memos-vector-recall-reference.json'
output.write_text(json.dumps(dict(upstream_sha256=hashlib.sha256(source.read_bytes()).hexdigest(),cases=cases,fulltext=fulltext),ensure_ascii=False,indent=2)+'\n',encoding='utf-8')
print(f'{len(cases)} vector recall reference cases')
