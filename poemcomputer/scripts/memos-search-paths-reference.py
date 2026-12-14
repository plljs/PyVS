"""Execute upstream path scheduler using its real ThreadPoolExecutor."""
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
method=next(n for n in original.body if isinstance(n,ast.FunctionDef) and n.name=='_retrieve_paths')
cls=ast.ClassDef(name='Reference',bases=[],keywords=[],body=[method],decorator_list=[])
env=dict(ContextThreadPoolExecutor=ThreadPoolExecutor,logger=SimpleNamespace(info=lambda *a:None),timed=lambda function:function)
exec(compile(ast.fix_missing_locations(ast.Module(body=[cls],type_ignores=[])),str(source),'exec',flags=__future__.annotations.compiler_flag),env)
obj=env['Reference']()
for suffix,path in [('working_memory','Working'),('long_term_and_user','LongTermAndUser'),('internet','Internet'),('keyword','Keyword'),('tool_memory','Tool'),('skill_memory','Skill'),('preference_memory','Preference')]:
    setattr(obj,'_retrieve_from_'+suffix,lambda *args,_path=path,**kwargs:[[_path,args[3]]])
cases=[]
for flags in range(16):
    obj.use_fulltext=bool(flags&1)
    options=dict(top_k=7,fulltext=obj.use_fulltext,tool=bool(flags&2),tool_top_k=8,skill=bool(flags&4),skill_top_k=4,preference=bool(flags&8),preference_top_k=9)
    expected=obj._retrieve_paths('query',None,[],{'user_id':'u','session_id':None},7,'fast','All',search_tool_memory=options['tool'],tool_mem_top_k=8,include_skill_memory=options['skill'],skill_mem_top_k=4,include_preference_memory=options['preference'],pref_mem_top_k=9)
    cases.append(dict(options=options,expected=expected))
output=root/'crates/poem-memory/tests/fixtures/memos-search-paths-reference.json'
output.write_text(json.dumps(dict(upstream_sha256=hashlib.sha256(source.read_bytes()).hexdigest(),cases=cases),indent=2)+'\n',encoding='utf-8')
print(f'{len(cases)} upstream path scheduling cases')
