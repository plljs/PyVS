"""Extract the task prompt and execute upstream fine parsing with a stub LLM."""
import ast
import __future__
import hashlib
import json
from pathlib import Path
from string import Template
from types import SimpleNamespace

root=Path(__file__).resolve().parents[1]
base=Path('C:/Users/ljs/Downloads/MemOS-main/src/memos/memories/textual/tree_text_memory/retrieve')
source=base/'task_goal_parser.py'
prompts=ast.parse((base/'utils.py').read_text(encoding='utf-8'))
prompt=next(ast.literal_eval(n.value) for n in prompts.body if isinstance(n,ast.Assign) and any(isinstance(t,ast.Name) and t.id=='TASK_PARSE_PROMPT' for t in n.targets))
(root/'crates/poem-memory/src/data/memos-task-parse-prompt.txt').write_text(prompt,encoding='utf-8')
tree=ast.parse(source.read_text(encoding='utf-8'))
cls=next(n for n in tree.body if isinstance(n,ast.ClassDef) and n.name=='TaskGoalParser')
utils=ast.parse((base/'retrieve_utils.py').read_text(encoding='utf-8'))
parse=next(n for n in utils.body if isinstance(n,ast.FunctionDef) and n.name=='parse_json_result')
logger=SimpleNamespace(**{key:lambda *a,**k:None for key in ['info','warning','error']})
class Goal:
    def __init__(self,**kwargs): self.__dict__.update(kwargs)
env=dict(Template=Template,TASK_PARSE_PROMPT=prompt,BaseLLM=None,FastTokenizer=lambda:None,ParsedTaskGoal=Goal,logger=logger,json=json,traceback=__import__('traceback'))
exec(compile(ast.Module(body=[parse,cls],type_ignores=[]),str(source),'exec',flags=__future__.annotations.compiler_flag),env)
cases=[]
for response in ['{"keys":["flowers"],"memories":["orchid"],"rephrased_instruction":"rewrite","internet_search":true}', '```json\n{"tags":["中文"],"goal_type":"qa"}\n```','prefix {"keys":["a"]','{}','invalid','{"rephrased_instruction":"","memories":[]}']:
    captured=[]
    def generate(messages): captured.append(messages[0]['content']); return response
    parser=env['TaskGoalParser'](SimpleNamespace(generate=generate))
    result=parser.parse('  user $context question  ',context='context $task',conversation=[{'role':'user','content':'hello'}],mode='fine')
    cases.append(dict(response=response,expected=result.__dict__,prompt=captured[0]))
output=root/'crates/poem-memory/tests/fixtures/memos-task-parser-reference.json'
output.write_text(json.dumps(dict(upstream_sha256=hashlib.sha256(source.read_bytes()).hexdigest(),cases=cases),ensure_ascii=False,indent=2)+'\n',encoding='utf-8')
print(f'{len(cases)} upstream fine-parser cases')
