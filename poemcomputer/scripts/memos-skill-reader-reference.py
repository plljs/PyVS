"""Execute unchanged upstream skill preparation/item methods with explicit model stubs."""
import ast, hashlib, json, uuid
from datetime import datetime
from pathlib import Path
from types import SimpleNamespace
root=Path(r'C:\Users\ljs\Downloads\MemOS-main\src\memos')
source=(root/'mem_reader/read_skill_memory/process_skill_memory.py').read_text(encoding='utf-8')
prompts={}
exec((root/'templates/skill_mem_prompt.py').read_text(encoding='utf-8'),prompts)
Path('crates/poem-memory/third_party/memos/skill-prompts.json').write_text(json.dumps({key:value for key,value in prompts.items() if key.isupper() and isinstance(value,str)},ensure_ascii=False,indent=2),encoding='utf-8')
class Model(SimpleNamespace): pass
class Item:
 def __init__(self,**kw): self.__dict__.update(kw)
ns=dict(json=json,uuid=uuid,datetime=datetime,TextualMemoryItem=Item,TreeNodeTextualMemoryMetadata=Model,
 logger=SimpleNamespace(warning=lambda *a,**k:None,info=lambda *a,**k:None),os=SimpleNamespace(getenv=lambda *a:None),detect_lang=lambda _: 'en',TASK_CHUNKING_PROMPT='{{messages}}',TASK_CHUNKING_PROMPT_ZH='{{messages}}')
ns.update({key:value for key,value in prompts.items() if key.isupper()})
names={'_split_task_chunk_by_llm','_reconstruct_messages_from_memory_items','create_skill_memory_item'}
nodes=[n for n in ast.parse(source).body if isinstance(n,ast.FunctionDef) and n.name in names]
for n in nodes:n.decorator_list=[]
module=ast.Module(body=[ast.ImportFrom(module='__future__',names=[ast.alias(name='annotations')],level=0)]+nodes,type_ignores=[])
exec(compile(ast.fix_missing_locations(module),'unchanged-upstream-skill','exec'),ns)
messages=[dict(role='user',content=str(i),idx=i) for i in range(6)]
chunks=[]
for name,response in [('inclusive_ranges',[dict(task_name='a',message_indices=[[0,2],4,[5]]),dict(task_name='a',message_indices=[[1,1]]),dict(task_name='b',message_indices=[[4,2],[],[1,2,3]])]),('python_negative_slices',[dict(task_name='a',message_indices=[[-3,-2],-1,[-9,99]])])]:
 calls=[]
 class LLM:
  def generate(self,messages,**k):
   calls.append(messages[0]['content'])
   return json.dumps(response)
 expected=list(ns['_split_task_chunk_by_llm'](LLM(),messages).items())
 chunks.append(dict(name=name,messages=messages,response=response,expected=expected,prompts=calls))
items=[]
for skill in [dict(name='Read',description='read report',trigger=['read'],procedure='steps'),dict(name='Update',description='updated',tags=['x'],update=True,old_memory_id='old-1',experience=['learn'],scripts={'a.py':'print(1)'},skill_source='auto_create'),dict(description='',tags=[],trigger=['fallback'],update=True,old_memory_id='')]:
 info=dict(user_id='u',session_id='s',origin='fixture')
 obj=ns['create_skill_memory_item'](skill,info,SimpleNamespace(embed=lambda texts:[[float(len(texts[0])),1.0]]),[],user_context=SimpleNamespace(manager_user_id='manager',project_id='project'))
 meta=dict(obj.metadata.__dict__)
 meta.pop('created_at');meta.pop('updated_at')
 items.append(dict(skill=skill,info=info,expected=dict(memory=obj.memory,metadata=meta),id=obj.id if skill.get('old_memory_id') else None))
Path('crates/poem-memory/tests/fixtures/skill_reader_reference.json').write_text(json.dumps(dict(source_sha256=hashlib.sha256(source.encode()).hexdigest(),stubs='Metadata/Item data containers; deterministic embedder; original functions unchanged',chunks=chunks,items=items),ensure_ascii=False,indent=2),encoding='utf-8')
