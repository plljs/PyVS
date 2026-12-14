"""Execute upstream tokenizer/stopword definitions with real Python Jieba."""
import ast
import __future__
import hashlib
import importlib
import importlib.metadata
import json
from pathlib import Path
import re

root=Path(__file__).resolve().parents[1]
source=Path('C:/Users/ljs/Downloads/MemOS-main/src/memos/memories/textual/tree_text_memory/retrieve/retrieve_utils.py')
tree=ast.parse(source.read_text(encoding='utf-8'))
classes=[node for node in tree.body if isinstance(node,ast.ClassDef) and node.name in ['FastTokenizer','StopwordManager']]
env=dict(re=re,importlib=importlib,require_python_package=lambda **kwargs:lambda function:function)
exec(compile(ast.Module(body=classes,type_ignores=[]),str(source),'exec',flags=__future__.annotations.compiler_flag),env)
words=sorted(env['StopwordManager'].get_stopwords())
data=root/'crates/poem-memory/src/data'
data.mkdir(exist_ok=True)
(data/'memos-stopwords.json').write_text(json.dumps(words,ensure_ascii=False,indent=2)+'\n',encoding='utf-8')
texts=['The user likes ORCHID flowers in a garden.','中文分词测试：用户喜欢兰花和玫瑰。','我来到北京清华大学','南京市长江大桥','Rust记忆系统 memory 2026','abc_def café 123 ４５６','hello世界','这是一个关于记忆和偏好的测试','', '🙂 a b 1 two','abc中文中文','abc中文','foo-bar don\'t stop','重复重复的词语','用户计划明天去上海旅行，然后回北京。']
cases=[]
for jieba in [False,True]:
    for stopwords in [False,True]:
        tokenizer=env['FastTokenizer'](use_jieba=jieba,use_stopwords=stopwords)
        for text in texts:
            cases.append(dict(text=text,use_jieba=jieba,use_stopwords=stopwords,expected=tokenizer.tokenize_mixed(text)))
result=dict(upstream_sha256=hashlib.sha256(source.read_bytes()).hexdigest(),jieba_version=importlib.metadata.version('jieba'),cases=cases)
output=root/'crates/poem-memory/tests/fixtures/memos-tokenizer-reference.json'
output.write_text(json.dumps(result,ensure_ascii=False,indent=2)+'\n',encoding='utf-8')
print(f'{len(words)} stopwords, {len(cases)} tokenization cases')
