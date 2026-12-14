"""Execute upstream Neo4j node methods, capturing driver parameters without a DB."""
import ast
import __future__
import copy
import datetime
import hashlib
import json
from pathlib import Path
from types import SimpleNamespace

root = Path(__file__).resolve().parents[1]
source = Path('C:/Users/ljs/Downloads/MemOS-main/src/memos/graph_dbs/neo4j.py')
tree = ast.parse(source.read_text(encoding='utf-8'))
helpers = [n for n in tree.body if isinstance(n, ast.FunctionDef) and n.name in {
    '_prepare_node_metadata', '_flatten_info_fields', '_sanitize_neo4j_value', '_sanitize_neo4j_metadata'}]
original = next(n for n in tree.body if isinstance(n, ast.ClassDef) and n.name == 'Neo4jGraphDB')
methods = [n for n in original.body if isinstance(n, ast.FunctionDef) and n.name in {'add_node', 'add_nodes_batch'}]
cls = ast.ClassDef(name='Reference', bases=[], keywords=[], body=methods, decorator_list=[])
class Clock:
    @staticmethod
    def utcnow():
        return datetime.datetime(2026, 10, 16, 0, 0, 0, 123456)
class Driver:
    def session(self, **kwargs): return self
    def __enter__(self): return self
    def __exit__(self, *args): return False
    def run(self, query, **kwargs): self.parameters = kwargs
logger = SimpleNamespace(**{name: lambda *a, **k: None for name in ['info', 'debug', 'warning', 'error']})
env = dict(json=json, datetime=Clock, logger=logger)
module = ast.fix_missing_locations(ast.Module(body=helpers + [cls], type_ignores=[]))
exec(compile(module, str(source), 'exec', flags=__future__.annotations.compiler_flag), env)
obj = env['Reference']()
obj.config = SimpleNamespace(user_name='tenant', use_multi_db=False)
obj.db_name = 'neo4j'
obj.driver = Driver()
inputs = [{}, {'sources': []}, {'sources': None}, {'embedding': ['1.5', True, 2]},
          {'info': {'key': 'nested', 'details': {'z': 1, 'a': '中文'}}},
          {'key': 'outer', 'info': {'key': 'inner', 'extra': 5}},
          {'sources': [{'text': '中文😀', 'title': 'a\nb'}, 'quoted', None]},
          {'mixed': [{'x': 1}, None, True, [1, '中文']]},
          {'created_at': None, 'updated_at': '2025-01-01T00:00:00', 'delete_time': None},
          {'info': {'sources': [{'z': '中文', 'a': 1}]}},
          {'scalar_list': [None, True, 1, '中'], 'object': {'z': 0, 'a': {'z': 1, 'a': 2}}},
          {'sources': [{'small': 1e-7, 'large': 1e20}]},
          {'mixed': [{}, 1e-7, 1e20]}]
cases = []
for single in [True, False]:
    for index, metadata in enumerate(inputs):
        node = dict(id=f'node-{index}', memory='记忆', metadata=copy.deepcopy(metadata))
        if single:
            obj.add_node(**node)
            expected = obj.driver.parameters
        else:
            obj.add_nodes_batch([node])
            expected = obj.driver.parameters['nodes'][0]
        cases.append(dict(single=single, metadata=metadata, expected=expected))
output = root / 'crates/poem-api/tests/fixtures/memos-neo4j-node-reference.json'
output.write_text(json.dumps(dict(upstream_sha256=hashlib.sha256(source.read_bytes()).hexdigest(),
    now='2026-10-16T00:00:00.123456', cases=cases), ensure_ascii=False, indent=2) + '\n', encoding='utf-8')
print(f'{len(cases)} upstream node preparation cases')
