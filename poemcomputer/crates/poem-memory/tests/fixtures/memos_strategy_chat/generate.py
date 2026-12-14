"""Generate fixtures and prompts from the real upstream StrategyStruct AST."""
import ast, hashlib, json, pathlib, types
source_path=pathlib.Path('C:/Users/ljs/Downloads/MemOS-main/src/memos/mem_reader/strategy_struct.py')
source=source_path.read_text(encoding='utf-8');tree=ast.parse(source)
method=next(node for node in ast.walk(tree) if isinstance(node,ast.FunctionDef) and node.name=='get_scene_data_info')
namespace={};exec(compile(ast.Module(body=[method],type_ignores=[]),str(source_path),'exec'),namespace)
cases=[]
for config,scenes in [
    ({'chunk_type':'content_length','chunk_length':5},[[{'role':'user','content':text} for text in ['中😀','ab','cd','oversizedmessage','x']]]),
    ({'chunk_type':'content_length','chunk_length':0},[[],[{'role':'system','content':'a'},{'role':'user','content':'b'},{'role':'assistant','content':'c'}]]),
    ({'chunk_type':'default','chunk_session':4,'chunk_overlap':2},[[{'role':'user','content':str(i)} for i in range(11)],[],[{'role':'assistant','content':'one'}]]),
    ({'chunk_type':'another','chunk_session':3,'chunk_overlap':0},[[{'role':'user','content':str(i)} for i in range(7)]])]:
    self=types.SimpleNamespace(chat_chunker=config)
    groups=namespace['get_scene_data_info'](self,scenes,'chat')
    cases.append({'config':config,'scenes':scenes,'groups':groups})
fixture={'upstream_sha256':hashlib.sha256(source.encode()).hexdigest(),'cases':cases}
pathlib.Path('crates/poem-memory/tests/fixtures/memos_strategy_chat/upstream.json').write_text(json.dumps(fixture,ensure_ascii=False,indent=2),encoding='utf-8')
prompt_path=source_path.parent.parent/'templates'/'mem_reader_strategy_prompts.py'
tree=ast.parse(prompt_path.read_text(encoding='utf-8'))
prompts={node.targets[0].id:ast.literal_eval(node.value) for node in tree.body if isinstance(node,ast.Assign)}
pathlib.Path('crates/poem-memory/third_party/memos/strategy-reader-prompts.json').write_text(json.dumps(prompts,ensure_ascii=False,indent=2),encoding='utf-8')
