"""Generate language fixtures by executing the original MemOS function AST."""
import ast
import json
import re
import random
from pathlib import Path

root = Path(__file__).resolve().parents[1]
source = Path(r"C:\Users\ljs\Downloads\MemOS-main\src\memos\mem_reader\read_multi_modal\utils.py")
tree = ast.parse(source.read_text(encoding="utf-8"))
function = next(node for node in tree.body if isinstance(node, ast.FunctionDef) and node.name == "detect_lang")
env = {"re": re}
exec(compile(ast.fix_missing_locations(ast.Module(body=[function], type_ignores=[])), str(source), "exec"), env)
texts = ["", "中文", "English", "𠀀𠀁", "中文文abcdefg", "中文abcd", "user: 中文 https://example.com/path", "image_id='long_opaque_identifier' file_data 中文", "[11:32 AM on 04 March, 2026] 中文", "[2025-01-01 10:00] 12345", "中文 e\u0301", "中文 ²Ⅲ", "文本١٢٣"]
rng = random.Random(311511)
tokens = ["中文", "文字", "abc", "user:", "assistant:", "[2025-01-01 10:00]", "image_id=abc123", "type", "https://example.com/test", " ", "🙂", "123", "e\u0301"]
texts.extend(" ".join(rng.choice(tokens) for _ in range(rng.randrange(1, 25))) for _ in range(100))
cases = [{"text": text, "language": env["detect_lang"](text)} for text in texts]
destination = root / "crates/poem-memory/tests/fixtures/memos-language-golden.json"
destination.write_text(json.dumps(cases, ensure_ascii=False, indent=2), encoding="utf-8")
print(f"Generated {len(cases)} original-function cases")
