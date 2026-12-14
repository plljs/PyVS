"""Execute unchanged upstream skill LLM methods; deterministic providers and executor."""
import ast,copy,hashlib,json,os,re
from pathlib import Path
from types import SimpleNamespace
root=Path(r'C:\Users\ljs\Downloads\MemOS-main\src\memos')
source=(root/'mem_reader/read_skill_memory/process_skill_memory.py').read_text(encoding='utf-8')
class Immediate:
 def __init__(self,fn,*args,**kw):
  try:self.value,self.error=fn(*args,**kw),None
  except Exception as e:self.value,self.error=None,e
 def result(self):
  if self.error:raise self.error
  return self.value
class Executor:
 def __init__(self,**kw):pass
 def __enter__(self):return self
 def __exit__(self,*args):pass
 def submit(self,fn,*args,**kw):return Immediate(fn,*args,**kw)
class Model:
 def __init__(self,responses):self.responses=list(responses);self.calls=[]
 def generate(self,messages,**kw):
  self.calls.append(messages[0]['content'])
  response=self.responses.pop(0)
  if response is None:raise RuntimeError('fixture failure')
  return response
class Item:
 def __init__(self,raw):self.raw=raw;self.memory=raw['memory'];self.metadata=SimpleNamespace(**raw['metadata'])
 def model_dump(self):return copy.deepcopy(self.raw)
ns=dict(copy=copy,json=json,re=re,os=SimpleNamespace(getenv=lambda *args:None),timed=lambda fn:fn,
 logger=SimpleNamespace(info=lambda *a,**k:None,warning=lambda *a,**k:None,debug=lambda *a,**k:None),
 ContextThreadPoolExecutor=Executor,as_completed=lambda futures:iter(futures))
exec((root/'templates/skill_mem_prompt.py').read_text(encoding='utf-8'),ns)
def execute(nodes):
 for node in nodes:node.decorator_list=[]
 module=ast.Module(body=[ast.ImportFrom(module='__future__',names=[ast.alias(name='annotations')],level=0)]+nodes,type_ignores=[])
 exec(compile(ast.fix_missing_locations(module),'unchanged-upstream-skills','exec'),ns)
execute([node for node in ast.parse((root/'mem_reader/read_multi_modal/utils.py').read_text(encoding='utf-8')).body if isinstance(node,ast.FunctionDef) and node.name=='detect_lang'])
names={'_rewrite_query','_extract_skill_memory_by_llm','_extract_skill_memory_by_llm_md','_generate_content_by_llm','_batch_generate_skill_details'}
execute([node for node in ast.parse(source).body if isinstance(node,ast.FunctionDef) and node.name in names])
def raw(kind='SkillMemory',id='old',text='old memory'):
 return dict(id=id,memory=text,metadata=dict(memory_type=kind,sources=[dict(role='user',content='previous')],name='old skill',description='old description',procedure='steps',experience=['x'],preference=[],examples=[],tags=['old'],scripts={'old.py':'pass'},others={'old.md':'docs'}))
schema=[]
for markdown,lang,old,responses in [(False,'en',[],['{"name":"new","description":"new skill"}']),(False,'en',[raw()],['bad',None,'{"update":true,"old_memory_id":"old"}']),(True,'en',[],['{"update":true,"old_memory_id":"hallucinated"}']),(True,'zh',[raw()],['{"name":"中文"}']),(True,'en',[raw(),raw('UserMemory',id='u')],['```json\n{"scripts":["Read {context}"],"others":{}}\n```']),(True,'en',[],['null']),(False,'en',[],['invalid']*3)]:
 messages=[dict(role='user',content='请处理文档' if lang=='zh' else 'Read report {chat_history} literally')]
 history=[dict(role='assistant',content='historical 中文 and braces {messages}'+('x'*30))]
 model=Model(responses)
 expected=ns['_extract_skill_memory_by_llm_md' if markdown else '_extract_skill_memory_by_llm'](messages,[Item(i) for i in old],model,history,chat_history_max_length=25)
 schema.append(dict(markdown=markdown,messages=messages,history=history,history_limit=25,old=old,responses=responses,prompts=model.calls,expected=expected))
rewrite=[]
for enabled,response in [(False,'unused'),(True,'  search report  '),(True,None),(True,'   ')]:
 messages=[dict(role='user',content='original query')];model=Model([response]);expected=ns['_rewrite_query']('report',messages,model,enabled)
 rewrite.append(dict(enabled=enabled,response=response,messages=messages,prompts=model.calls,expected=expected))
details=[]
for skills,responses in [([dict(name='a',scripts=['first req'],tool=['read'],others={'a.md':'summary {context}'}),dict(name='b',scripts=['last req'],others={})],['{"a.py":"print(1)"}','["read"]','  documentation  ','{"b.py":"print(2)"}']),([dict(name='empty',scripts=[],tool=None,others={})],[]),([dict(name='errors',scripts=['s'],tool=['t'],others={'a.md':'summary'})],[None,'not json',None])]:
 messages=[dict(role='user',content='create scripts {requirements}')]
 related={'task':[Item(raw('ToolSchemaMemory',text='read(path)'))]}
 raw_skills=[(copy.deepcopy(skill),'task',messages) for skill in skills]
 model=Model(responses)
 expected=ns['_batch_generate_skill_details'](raw_skills,related,model)
 details.append(dict(skills=skills,messages=messages,related=[raw('ToolSchemaMemory',text='read(path)')],responses=responses,prompts=model.calls,expected=expected))
Path('crates/poem-memory/tests/fixtures/skill_extraction_reference.json').write_text(json.dumps(dict(source_sha256=hashlib.sha256(source.encode()).hexdigest(),stubs='unchanged functions; deterministic model responses and synchronous controlled executor; data containers',schema=schema,rewrite=rewrite,details=details),ensure_ascii=False,indent=2),encoding='utf-8')
