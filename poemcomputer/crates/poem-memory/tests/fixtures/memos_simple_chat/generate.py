"""Regenerate against unmodified real upstream window methods and tiktoken."""
import ast, copy, hashlib, json, pathlib, types
import tiktoken
from typing import Any
path=pathlib.Path('C:/Users/ljs/Downloads/MemOS-main/src/memos/mem_reader/simple_struct.py')
source=path.read_text(encoding='utf-8');tree=ast.parse(source)
names={'get_scene_data_info','_iter_chat_windows'}
functions=[node for node in ast.walk(tree) if isinstance(node,ast.FunctionDef) and node.name in names]
namespace={'Any':Any,'copy':copy,'logger':types.SimpleNamespace(warning=lambda *args:None)}
exec(compile(ast.Module(body=functions,type_ignores=[]),str(path),'exec'),namespace)
encoder=tiktoken.encoding_for_model('gpt-4o-mini')
cases=[]
scenes=[['skip',{},None,[{'role':' User ','content':'喜欢茶，今天准备买新茶叶。'*6,'chat_time':f'2026-10-14 10:{i:02d}:00'} for i in range(19)]+[{'role':'tool','content':'skip'},{'role':'user','content':[]},{'role':'user','content':''}]],[[{'role':'system','content':'Policy'},{'role':'assistant','content':'I can help.'},{'role':'user','content':'Hello <|endoftext|> world!'}]],[[{'role':'user','content':'Very long message. '*120},{'role':'assistant','content':'Short reply.'}]]]
for maximum,scene in zip([60,0,8],scenes):
    self=types.SimpleNamespace(chat_window_max_tokens=maximum,_count_tokens=lambda text:len(encoder.encode(text or '',disallowed_special=())))
    groups=namespace['get_scene_data_info'](self,scene,'chat')
    windows=[list(namespace['_iter_chat_windows'](self,group)) for group in groups]
    cases.append({'maximum':maximum,'scenes':scene,'groups':groups,'windows':windows})
out=pathlib.Path('crates/poem-memory/tests/fixtures/memos_simple_chat/upstream.json')
out.write_text(json.dumps({'upstream_sha256':hashlib.sha256(source.encode()).hexdigest(),'encoder':'o200k_base','cases':cases},ensure_ascii=False,indent=2),encoding='utf-8')

