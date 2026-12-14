"""Numeric oracle using the actual rank_bm25 and sklearn dependencies.

Run with .venv-memos-reference/Scripts/python.exe; tokenized inputs deliberately
exclude tokenizer differences. No model or external service is invoked.
"""
import importlib.metadata
import inspect
import hashlib
import json
from pathlib import Path
import random
import ast
import __future__
from types import SimpleNamespace
import numpy as np
import rank_bm25
from rank_bm25 import BM25Okapi
from sklearn.feature_extraction.text import TfidfVectorizer

rng=random.Random(20261015)
upstream=Path('C:/Users/ljs/Downloads/MemOS-main/src/memos/memories/textual/tree_text_memory/retrieve/bm25_util.py')
tree=ast.parse(upstream.read_text(encoding='utf-8'))
method=next(method for node in tree.body if isinstance(node,ast.ClassDef) and node.name=='EnhancedBM25' for method in node.body if isinstance(method,ast.FunctionDef) and method.name=='_search_docs')
namespace=dict(np=np,TfidfVectorizer=TfidfVectorizer,logger=SimpleNamespace(info=lambda *a:None,debug=lambda *a:None,error=lambda *a:None))
exec(compile(ast.Module(body=[method],type_ignores=[]),str(upstream),'exec',flags=__future__.annotations.compiler_flag),namespace)
engine=SimpleNamespace(_prepare_corpus_data=lambda corpus,corpus_name:BM25Okapi(corpus),_tokenize_doc=lambda value:value)
cases=[]
for i in range(120):
    vocabulary=['orchid','garden','rose','兰花','偏好','🙂','shared']
    corpus=[rng.choices(vocabulary,k=rng.randrange(1,18)) for _ in range(rng.randrange(1,12))]
    query=rng.choices(vocabulary+['missing'],k=rng.randrange(8))
    bm25=BM25Okapi(corpus).get_scores(list(dict.fromkeys(query))).tolist()
    tfidf=TfidfVectorizer(tokenizer=lambda doc:doc,preprocessor=lambda doc:doc,token_pattern=None,lowercase=False)
    matrix=tfidf.fit_transform(corpus)
    scores=(matrix*tfidf.transform([query]).T).toarray().flatten().tolist()
    hits=namespace['_search_docs'](engine,query,corpus,top_k=3,use_tfidf=True)
    cases.append(dict(corpus=corpus,query=query,bm25=bm25,tfidf=scores,hits=hits))
root=Path(__file__).resolve().parents[1]
result=dict(packages={name:importlib.metadata.version(name) for name in ['numpy','rank-bm25','scikit-learn']},upstream_sha256=hashlib.sha256(upstream.read_bytes()).hexdigest(),rank_bm25_sha256=hashlib.sha256(Path(inspect.getfile(rank_bm25)).read_bytes()).hexdigest(),cases=cases)
output=root/'crates/poem-memory/tests/fixtures/memos-bm25-reference.json'
output.write_text(json.dumps(result,ensure_ascii=False,indent=2)+'\n',encoding='utf-8')
print(f'{len(cases)} numerical cases -> {output}')
