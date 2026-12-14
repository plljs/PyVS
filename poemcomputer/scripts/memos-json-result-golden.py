"""Reference fixtures generated from MemOS's original JSON parser function."""
import ast
import json
import logging
import re
from pathlib import Path
root = Path(__file__).resolve().parents[1]
source = Path(r"C:\Users\ljs\Downloads\MemOS-main\src\memos\mem_reader\read_multi_modal\utils.py")
tree = ast.parse(source.read_text(encoding="utf-8"))
function = next(node for node in tree.body if isinstance(node, ast.FunctionDef) and node.name == "parse_json_result")
logger = logging.getLogger("reference")
logger.disabled = True
env = {"json": json, "re": re, "logger": logger}
exec(compile(ast.fix_missing_locations(ast.Module(body=[function], type_ignores=[])), str(source), "exec"), env)
texts = ["", "no object", "{}", '{"a":1}', '{"a":1', '{"items":[1,2', r'{"path":"C:\q"}', '{"a":"brace {"}', '[1,2]', 'before {"a":1} after', '{"nested":{"a":1', '{"a":1} {"b":2}']
for language in ["json", "JSON", ""]:
    for body in ['{"a":1}', '{"items":[1,2]}', '{"a":1']:
        texts.append(f"explanation\n```{language}\n{body}\n```\nend")
cases = [{"text": text, "result": env["parse_json_result"](text)} for text in texts]
(root / "crates/poem-memory/tests/fixtures/memos-json-result-golden.json").write_text(json.dumps(cases, ensure_ascii=False, indent=2), encoding="utf-8")
print(f"Generated {len(cases)} original-function cases")
