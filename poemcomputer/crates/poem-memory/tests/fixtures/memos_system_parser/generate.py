"""Generate fixtures by executing compression helpers from the real upstream AST."""
import ast
import hashlib
import json
import pathlib
source_path = pathlib.Path('C:/Users/ljs/Downloads/MemOS-main/src/memos/mem_reader/read_multi_modal/system_parser.py')
source = source_path.read_text(encoding='utf-8')
tree = ast.parse(source)
names = {'remove_descriptions', 'keep_first_layer_params', 'format_tool_schema_readable'}
functions = [node for node in ast.walk(tree) if isinstance(node, ast.FunctionDef) and node.name in names]
namespace = {}
exec(compile(ast.Module(body=functions, type_ignores=[]), str(source_path), 'exec'), namespace)
cases = [
    "[{'name':'read','parameters':{'properties':{'options':{'type':'object','properties':{'secret':{'type':'string'}},'description':'omit'},'path':{'type':'string'}},'required':['path']},'description':'omit'}]",
    "[{'type':'function','function':{'name':'choose','parameters':{'properties':{'mode':{'enum':[True,None,2]}},'required':['mode']}}}]",
    "[{}, {'name':'ping'}, {'type':'function','function':{}}, {'name':'nested','parameters':{'properties':{'array':{'type':'array','items':{'type':'string'},'enum':['a','b']}}}}]",
]
output = []
for text in cases:
    schema = ast.literal_eval(text)
    compressed = namespace['format_tool_schema_readable'](namespace['remove_descriptions'](namespace['keep_first_layer_params'](schema)))
    output.append({'input':text,'normalized':schema,'compressed':compressed})
path = pathlib.Path('crates/poem-memory/tests/fixtures/memos_system_parser/upstream.json')
path.write_text(json.dumps({'upstream_sha256':hashlib.sha256(source.encode()).hexdigest(),'cases':output}, ensure_ascii=False, indent=2), encoding='utf-8')
