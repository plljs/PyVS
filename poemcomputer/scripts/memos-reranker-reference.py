"""Generate algorithm fixtures by executing selected local upstream AST definitions.

No provider imports, requests or model calls. Dependency stubs only supply object
containers/logging/base classes; matching, boosting, preparation and reconstruction
methods execute the upstream source unchanged. Run with Python >=3.10.
"""
import argparse
import ast
import __future__
from collections import defaultdict
from collections.abc import Iterable
from copy import deepcopy
import hashlib
import math
import json
from pathlib import Path
import random
import re
from types import SimpleNamespace


class Container:
    def __init__(self, **kwargs):
        self.__dict__.update(kwargs)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('--upstream', default='C:/Users/ljs/Downloads/MemOS-main')
    args = parser.parse_args()
    root = Path(args.upstream) / 'src/memos/reranker'
    hashes = {}
    env = dict(re=re, math=math, Iterable=Iterable, deepcopy=deepcopy, defaultdict=defaultdict,
               BaseModel=Container, BaseReranker=object, BaseRerankerStrategy=object, BaseHandler=object,
               SourceMessage=Container, TextualMemoryItem=Container,
               logger=SimpleNamespace(warning=lambda *a: None, info=lambda *a: None),
               _env_enabled=lambda *a: False, _ENV_MMR_CANDIDATE_PRUNING='off')
    env['_TAG1'] = re.compile(r'^\s*\[[^\]]*\]\s*')

    def load(name, classes=None, functions=None, methods=None):
        path = root / name
        source = path.read_bytes()
        hashes[name] = hashlib.sha256(source).hexdigest()
        tree = ast.parse(source, filename=str(path))
        selected = []
        for node in tree.body:
            if isinstance(node, ast.ClassDef) and (classes is None or node.name in classes):
                if methods is not None:
                    node.body = [m for m in node.body if isinstance(m, ast.FunctionDef) and m.name in methods]
                selected.append(node)
            elif isinstance(node, ast.FunctionDef) and functions and node.name in functions:
                selected.append(node)
        module = ast.Module(body=selected, type_ignores=[])
        exec(compile(module, str(path), 'exec', flags=__future__.annotations.compiler_flag), env)

    load('http_bge.py', classes={'HTTPBGEReranker'}, functions={'_value_matches'},
         methods={'_get_attr_or_key', '_apply_boost_generic'})
    client = env['HTTPBGEReranker']()
    client.boost_weights = {'user_id': .5, 'tags': .2, 'session_id': .3}
    client.boost_default = .1
    client.warn_unknown_filter_keys = False
    cases = []
    rng = random.Random(20261015)
    for i in range(100):
        item = {'metadata': {'user_id': rng.choice(['a', 'b']), 'tags': rng.sample(['x', 'y', 'z'], rng.randrange(4)), 'custom': i % 3}}
        priority = {'user_id': rng.choice(['a', 'c']), 'tags': rng.choice(['x', ['x', 'z']]), 'metadata.custom': i % 2, 'missing': 'ignored'}
        score = rng.uniform(-.5, 1.5)
        cases.append(dict(item=item, priority=priority, score=score,
                          expected=client._apply_boost_generic(item, score, priority)))

    load('strategies/dialogue_common.py', functions={'strip_memory_tags', 'extract_content'})
    load('strategies/single_turn.py')
    load('strategies/singleturn_outmem.py')
    load('strategies/concat_background.py')
    load('strategies/concat_docsource.py')
    items = [dict(id='m1', memory='[tag] flower preference', metadata=dict(background='garden', sources=[dict(content='喜欢兰花', chat_time='2026-10-15'), dict(content='记住了', chat_time=''), dict(content='also roses', chat_time='later')])), dict(id='m2', memory='second', metadata=dict(background='', sources=[dict(content='file text', type='file', chat_time=''), dict(content='answer', chat_time='')]))]
    def objects():
        return [Container(id=i['id'], memory=i['memory'], metadata=Container(background=i['metadata']['background'], sources=[Container(**({'type':'chat'} | s)) for s in i['metadata']['sources']])) for i in items]
    strategies = []
    for name, cls in [('single_turn','SingleTurnStrategy'), ('singleturn_outmem','SingleTurnOutMemStrategy'), ('concat_background','ConcatBackgroundStrategy'), ('concat_docsource','ConcatDocSourceStrategy')]:
        strategy = env[cls]()
        original = objects()
        tracker, mapping, docs = strategy.prepare_documents('query', original, 10)
        # Full aligned indices also satisfy upstream concat strategies' scores[idx].
        indices = list(range(len(docs)))
        scores = [.2 + .1 * i for i in indices]
        reconstructed = strategy.reconstruct_items(indices, scores, tracker, mapping, 10, graph_results=original, documents=docs)
        strategies.append(dict(strategy=name, items=items, documents=docs, scores=list(zip(indices,scores)), expected=[dict(id=i.id, memory=i.memory, score=s) for i,s in reconstructed]))
    load('../api/handlers/search_handler.py', classes={'SearchHandler'}, methods={'_dice_similarity','_bigram_similarity','_tfidf_similarity'})
    alphabet = 'aab 世界兰花!?🙂'
    text_cases = []
    for _ in range(150):
        a = ''.join(rng.choices(alphabet,k=rng.randrange(30)))
        b = ''.join(rng.choices(alphabet,k=rng.randrange(30)))
        cls = env['SearchHandler']
        text_cases.append(dict(a=a,b=b,dice=cls._dice_similarity(a,b),bigram=cls._bigram_similarity(a,b),tfidf=cls._tfidf_similarity(a,b)))
    load('../api/handlers/search_handler.py', classes={'SearchHandler'}, methods={'_mmr_dedup_text_memories','_prune_mmr_candidates_by_bucket','_mmr_candidate_score','_extract_embeddings','_is_text_highly_similar_optimized','_dice_similarity','_bigram_similarity','_tfidf_similarity'})
    def cosine_matrix(vectors):
        def cosine(a,b):
            norm = math.sqrt(sum(x*x for x in a))*math.sqrt(sum(x*x for x in b))
            return sum(x*y for x,y in zip(a,b))/norm if norm else 0.0
        return [[cosine(a,b) for b in vectors] for a in vectors]
    env['cosine_similarity_matrix'] = cosine_matrix
    handler = env['SearchHandler']()
    handler.logger = env['logger']
    mmr_cases = []
    for iteration in range(60):
        data = dict(text_mem=[],pref_mem=[],tool_mem=[{'memories':[{'memory':'untouched'}]}])
        vectors = []
        for kind in ['text_mem','pref_mem']:
            for bucket in range(rng.randrange(1,3) if kind == 'text_mem' else rng.randrange(3)):
                memories = []
                for j in range(rng.randrange(1,7)):
                    vector = [rng.uniform(-1,1) for _ in range(3)]
                    vectors.append(vector)
                    text = rng.choice(['重复记忆','repeated text','orchid '+str(j),'garden '+str(iteration)])
                    memories.append(dict(memory=text,metadata={'embedding':vector,'relativity':rng.random(),'score':rng.random()}))
                data[kind].append(dict(cube_id=str(bucket),memories=memories,total_nodes=len(memories)))
        text_k, pref_k = rng.randrange(5), rng.randrange(4)
        expected = handler._mmr_dedup_text_memories(deepcopy(data),text_k,pref_k)
        mmr_cases.append(dict(input=data,text_top_k=text_k,pref_top_k=pref_k,matrix=cosine_matrix(vectors),expected=expected))
    env['_env_enabled'] = lambda *args: True
    env['_MMR_CANDIDATE_MULTIPLIER'] = 2
    pruning_cases = []
    for case in mmr_cases:
        data = deepcopy(case['input'])
        for bucket in data['text_mem']:
            for i,memory in enumerate(bucket['memories']):
                memory['metadata']['memory_type'] = ['WorkingMemory','LongTermMemory'][i%2]
        expected = handler._prune_mmr_candidates_by_bucket(deepcopy(data),text_top_k=case['text_top_k'],pref_top_k=case['pref_top_k'])
        pruning_cases.append(dict(input=data,text_top_k=case['text_top_k'],pref_top_k=case['pref_top_k'],expected=expected))
    result = dict(upstream_sha256=hashes, boost=cases, strategies=strategies,text_similarity=text_cases,mmr=mmr_cases,pruning=pruning_cases)
    output = Path(__file__).resolve().parents[1] / 'crates/poem-api/tests/fixtures/memos-reranker-reference.json'
    output.parent.mkdir(parents=True, exist_ok=True)
    output.write_text(json.dumps(result, ensure_ascii=False, indent=2) + '\n', encoding='utf-8')
    print(f'{len(cases)} boost cases, {len(strategies)} strategies, {len(text_cases)} text cases, {len(mmr_cases)} MMR cases -> {output}')


if __name__ == '__main__':
    main()
