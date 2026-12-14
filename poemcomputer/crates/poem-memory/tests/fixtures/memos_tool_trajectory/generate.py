"""Execute the actual upstream trajectory methods with controlled model/embed replies.

Only decorators are removed from methods. Python 3.9 needs a PEP604 ->
typing.Union/instance-check tuple syntax rewrite when loading the real models.
No model extraction result in this fixture is represented as live model quality.
"""
import ast, copy, hashlib, json, pathlib, re, sys, types
from typing import Any, Union

root = pathlib.Path('C:/Users/ljs/Downloads/MemOS-main/src/memos')
reader_path = root/'mem_reader/multi_modal_struct.py'
simple_path = root/'mem_reader/simple_struct.py'
item_path = root/'memories/textual/item.py'
prompt_path = root/'templates/tool_mem_prompts.py'
def methods(path, names):
    tree = ast.parse(path.read_text(encoding='utf-8'))
    result = [n for n in ast.walk(tree) if isinstance(n, ast.FunctionDef) and n.name in names]
    for node in result: node.decorator_list=[]
    return result
class AnnotationCompatibility(ast.NodeTransformer):
    def visit_Call(self,node):
        if isinstance(node.func,ast.Name) and node.func.id in {'isinstance','issubclass'} and len(node.args)==2:
            def flatten(value):
                return flatten(value.left)+flatten(value.right) if isinstance(value,ast.BinOp) and isinstance(value.op,ast.BitOr) else [value]
            if isinstance(node.args[1],ast.BinOp) and isinstance(node.args[1].op,ast.BitOr):node.args[1]=ast.copy_location(ast.Tuple(elts=flatten(node.args[1]),ctx=ast.Load()),node.args[1])
        return self.generic_visit(node)
    def visit_BinOp(self, node):
        self.generic_visit(node)
        if isinstance(node.op, ast.BitOr):
            return ast.copy_location(ast.Subscript(value=ast.Name(id='Union',ctx=ast.Load()),slice=ast.Tuple(elts=[node.left,node.right],ctx=ast.Load()),ctx=ast.Load()),node)
        return node
module=types.ModuleType('upstream_tool_trajectory_item_models');sys.modules[module.__name__]=module
module.__dict__['Union']=Union
item_tree=AnnotationCompatibility().visit(ast.parse(item_path.read_text(encoding='utf-8')))
exec(compile(ast.fix_missing_locations(item_tree),str(item_path),'exec'),module.__dict__)
prompt_ns={};exec(compile(ast.parse(prompt_path.read_text(encoding='utf-8')),str(prompt_path),'exec'),prompt_ns)
prompts={key:value for key,value in prompt_ns.items() if key.startswith('TOOL_TRAJECTORY_PROMPT_')}
ns={'json':json,'re':re,'Any':Any,'UserContext':Any,'TextualMemoryItem':module.TextualMemoryItem,'TreeNodeTextualMemoryMetadata':module.TreeNodeTextualMemoryMetadata,'logger':types.SimpleNamespace(error=lambda *a:None)}
ns.update(prompts)
# This detector is also executed from the actual upstream function.
detect_path=root/'mem_reader/read_multi_modal/utils.py'
found=[]
for path in (root/'mem_reader').rglob('*.py'):
    tree=ast.parse(path.read_text(encoding='utf-8'))
    found=[n for n in tree.body if isinstance(n,ast.FunctionDef) and n.name=='detect_lang']
    if found: detect_path=path;break
exec(compile(ast.Module(body=found,type_ignores=[]),str(detect_path),'exec'),ns)
utils=root/'mem_reader/utils.py'
exec(compile(ast.Module(body=methods(utils,{'derive_key'}),type_ignores=[]),str(utils),'exec'),ns)
nodes=methods(reader_path,{'_get_llm_tool_trajectory_response','_process_tool_trajectory_fine'})+methods(simple_path,{'_make_memory_item'})
future=ast.ImportFrom(module='__future__',names=[ast.alias(name='annotations')],level=0)
exec(compile(ast.fix_missing_locations(ast.Module(body=[future]+nodes,type_ignores=[])),str(reader_path),'exec'),ns)
class Reader:
    _get_llm_tool_trajectory_response=ns['_get_llm_tool_trajectory_response']
    _process_tool_trajectory_fine=ns['_process_tool_trajectory_fine']
    _make_memory_item=ns['_make_memory_item']
    def __init__(self,response):
        self.calls=[];self.embedded=[];self.response=response;self.general_llm=self;self.embedder=self
    def generate(self,messages):
        self.calls.append(messages)
        if self.response=='__MODEL_ERROR__':raise RuntimeError('provider down')
        return self.response
    def embed(self,texts):
        self.embedded.extend(texts)
        if texts[0]=='bad embedding':raise RuntimeError('embedding unavailable')
        return [[0.25,0.75] for text in texts]
records=[{'trajectory':'Read file! Answer user.','correctness':'success','experience':'when reading then use the path','tool_used_status':[{'used_tool':'read','success_rate':1.0,'error_type':'','tool_experience':'provide path'}]},{'trajectory':'bad embedding'},{'trajectory':None},'bad row',{}]
cases=[]
specs=[('ordinary','user: hello',json.dumps(records)),('tool','tool: contents','```json\n'+json.dumps(records)+'\n```'),('schema','system: <tool_schema>\nread(path)\n</tool_schema>',json.dumps([records[0]])),('chinese','用户：请帮我查询北京天气，并检查今天的温度。\ntool: 今天北京晴朗，气温二十度。',json.dumps([records[0]])),('calls','assistant: [tool_calls]: read(path)',json.dumps([{}])),('malformed','tool: error','not json'),('exception','tool: error','__MODEL_ERROR__'),('wrong_top','tool: error','{"trajectory":"ignored"}'),('no_schema_close','<tool_schema>read','[]')]
info={'user_id':'alice','session_id':'session-real','origin':'upload-17','custom':{'keep':True}}
context=types.SimpleNamespace(manager_user_id='manager-a',project_id='project-a')
for name,text,response in specs:
    reader=Reader(response)
    raw=module.TextualMemoryItem(memory=text,metadata=module.TreeNodeTextualMemoryMetadata(sources=[{'type':'chat','role':'tool','content':text,'message_id':'source-message','tool_call_id':'call-7','file_info':{'chunk_index':2}}]))
    output=reader._process_tool_trajectory_fine([raw],info,user_context=context)
    values=[]
    for item in output:
        value=item.model_dump();value.pop('id',None)
        for key in ['created_at','updated_at']:value['metadata'].pop(key,None)
        values.append(value)
    cases.append({'name':name,'text':text,'response':response,'sources':raw.metadata.model_dump()['sources'],'info':info,'context':{'manager_user_id':context.manager_user_id,'project_id':context.project_id},'calls':reader.calls,'embedded':reader.embedded,'items':values})
out=pathlib.Path('crates/poem-memory/tests/fixtures/memos_tool_trajectory/upstream.json')
out.write_text(json.dumps({'source_sha256':{str(p.relative_to(root)):hashlib.sha256(p.read_bytes()).hexdigest() for p in [reader_path,simple_path,item_path,prompt_path,detect_path]},'execution':'actual upstream AST methods and actual Pydantic models; controlled fake model/embedder; PEP604 annotations/instance-check syntax adapted for Python 3.9','cases':cases},ensure_ascii=False,indent=2),encoding='utf-8')
pathlib.Path('crates/poem-memory/third_party/memos/tool-trajectory-prompts.json').write_text(json.dumps(prompts,ensure_ascii=False,indent=2),encoding='utf-8')
