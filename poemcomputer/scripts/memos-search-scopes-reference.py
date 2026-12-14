"""Capture actual Searcher memory path scope/quotas with COT disabled."""
import ast
import __future__
import hashlib
import json
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
from types import SimpleNamespace
root=Path(__file__).resolve().parents[1]
source=Path('C:/Users/ljs/Downloads/MemOS-main/src/memos/memories/textual/tree_text_memory/retrieve/searcher.py')
tree=ast.parse(source.read_text(encoding='utf-8'))
original=next(n for n in tree.body if isinstance(n,ast.ClassDef) and n.name=='Searcher')
names={'Working':'working_memory','LongTermAndUser':'long_term_and_user','Tool':'tool_memory','Skill':'skill_memory','Preference':'preference_memory'}
methods=[n for n in original.body if isinstance(n,ast.FunctionDef) and n.name in ['_retrieve_from_'+suffix for suffix in names.values()]+['_filter_intermediate_content']]
cls=ast.ClassDef(name='Reference',bases=[],keywords=[],body=methods,decorator_list=[])
env=dict(ContextThreadPoolExecutor=ThreadPoolExecutor,timed=lambda f:f,logger=SimpleNamespace(info=lambda *a:None))
exec(compile(ast.fix_missing_locations(ast.Module(body=[cls],type_ignores=[])),str(source),'exec',flags=__future__.annotations.compiler_flag),env)
obj=env['Reference']();obj.vec_cot=False;obj.use_fast_graph=False
obj._deduplicate_rawfile_results=lambda results,**kw:results
obj._maybe_rerank=lambda *a,**kw:[]
obj._query_embedding_for_rerank=lambda *a:None
cases=[]
for path,suffix in names.items():
    for memory_type in ['All','AllSummaryMemory','WorkingMemory','LongTermMemory','UserMemory','RawFileMemory','ToolSchemaMemory','ToolTrajectoryMemory','SkillMemory','PreferenceMemory','OuterMemory','unknown']:
        calls=[]
        def retrieve(**kw): calls.append([kw['memory_scope'],kw['top_k']]);return []
        obj.graph_retriever=SimpleNamespace(retrieve=retrieve)
        getattr(obj,'_retrieve_from_'+suffix)('query',SimpleNamespace(context=''),[],7,memory_type,rerank=False)
        # Worker completion order is not a contract; scope order is declared by submission.
        order={'LongTermMemory':0,'UserMemory':1,'RawFileMemory':2,'ToolSchemaMemory':0,'ToolTrajectoryMemory':1}
        calls.sort(key=lambda call:order.get(call[0],0))
        cases.append(dict(path=path,memory_type=memory_type,expected=calls))
output=root/'crates/poem-memory/tests/fixtures/memos-search-scopes-reference.json'
output.write_text(json.dumps(dict(upstream_sha256=hashlib.sha256(source.read_bytes()).hexdigest(),cases=cases),indent=2)+'\n',encoding='utf-8')
print(f'{len(cases)} upstream scope expansion cases')
