"""Capture actual upstream filtered vector Cypher without loading the Neo4j SDK."""
import ast
import __future__
import hashlib
import json
from pathlib import Path
from types import SimpleNamespace

root = Path(__file__).resolve().parents[1]
source = Path('C:/Users/ljs/Downloads/MemOS-main/src/memos/graph_dbs/neo4j.py')
tree = ast.parse(source.read_text(encoding='utf-8'))
original = next(n for n in tree.body if isinstance(n, ast.ClassDef) and n.name == 'Neo4jGraphDB')
names = {'search_by_embedding', '_build_filter_conditions_cypher', '_build_user_name_and_kb_ids_conditions_cypher'}
methods = [n for n in original.body if isinstance(n, ast.FunctionDef) and n.name in names]
cls = ast.ClassDef(name='Reference', bases=[], keywords=[], body=methods, decorator_list=[])
env = dict(logger=SimpleNamespace(info=lambda *a, **k: None), print=lambda *a, **k: None)
exec(compile(ast.fix_missing_locations(ast.Module(body=[cls], type_ignores=[])), str(source), 'exec', flags=__future__.annotations.compiler_flag), env)
class Driver:
    def session(self, **kwargs): return self
    def __enter__(self): return self
    def __exit__(self, *args): return False
    def run(self, query, parameters):
        self.query, self.parameters = query, parameters
        return []
obj = env['Reference']()
obj.config = SimpleNamespace(user_name='tenant', use_multi_db=False)
obj.db_name = 'neo4j'
obj.driver = Driver()
filters = [{}, {'id': 'one'}, {'tags': {'contains': 'rust'}}, {'id': {'in': ['one', 'two']}},
           {'memory': {'like': 'needle'}}, {'created_at': {'gte': '2026-01-01', 'lt': '2027-01-01'}},
           {'confidence': {'gt': 0.2, 'lte': 0.9}},
           {'or': [{'id': 'one'}, {'tags': {'contains': '中文'}}]},
           {'and': [{'status': 'activated'}, {'version': {'gte': 2}}]}]
cases = []
for scope in [None, 'LongTermMemory']:
    for priority in [None, {'session_id': 'session'}]:
        for filter in filters:
            conditions, parameters = obj._build_filter_conditions_cypher(filter)
            obj.search_by_embedding([0.2, 0.8], top_k=5, scope=scope, status='activated', search_filter=priority, filter=filter)
            cases.append(dict(scope=scope, priority=priority, filter=filter, conditions=conditions,
                              filter_parameters=parameters, query=obj.driver.query, parameters=obj.driver.parameters))
output = root / 'crates/poem-api/tests/fixtures/memos-neo4j-vector-reference.json'
output.write_text(json.dumps(dict(upstream_sha256=hashlib.sha256(source.read_bytes()).hexdigest(), cases=cases), ensure_ascii=False, indent=2)+'\n', encoding='utf-8')
print(f'{len(cases)} upstream filtered vector queries')
