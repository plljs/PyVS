"""Generate fixtures using the pinned upstream functions, without importing its SDK.

Only annotations and unrelated class methods are removed. Algorithms remain
the original wheel source under artifacts/langchain-{base,character}-1.0.0.py.
"""
import ast
import json
import logging
import random
import re
from pathlib import Path

root = Path(__file__).resolve().parents[1]
base = ast.parse((root / "artifacts/langchain-base-1.0.0.py").read_text(encoding="utf-8-sig"))
character = ast.parse((root / "artifacts/langchain-character-1.0.0.py").read_text(encoding="utf-8-sig"))
nodes = []
for tree, name, methods in [
    (base, "TextSplitter", {"__init__", "_join_docs", "_merge_splits"}),
    (character, "RecursiveCharacterTextSplitter", {"__init__", "_split_text", "split_text"}),
]:
    cls = next(node for node in tree.body if isinstance(node, ast.ClassDef) and node.name == name)
    cls.body = [node for node in cls.body if isinstance(node, ast.FunctionDef) and node.name in methods]
    if name == "TextSplitter":
        cls.bases = []
    nodes.append(cls)
nodes.insert(0, next(node for node in character.body if isinstance(node, ast.FunctionDef) and node.name == "_split_text_with_regex"))

class StripAnnotations(ast.NodeTransformer):
    def visit_arg(self, node):
        node.annotation = None
        return node
    def visit_FunctionDef(self, node):
        node.returns = None
        return self.generic_visit(node)
    def visit_AnnAssign(self, node):
        return ast.copy_location(ast.Assign(targets=[node.target], value=node.value or ast.Constant(None)), node)

module = StripAnnotations().visit(ast.Module(body=nodes, type_ignores=[]))
env = {"re": re, "logger": logging.getLogger(__name__)}
exec(compile(ast.fix_missing_locations(module), "upstream-recursive", "exec"), env)
rng = random.Random(210511)
texts = ["", " \n\t ", "中文测试文字", "one two three four five", "a\n\nb\n\nc", "\n\nabc\n\ndef\n", "abcdef", "甲乙丙。丁戊己。庚辛壬", "你好！世界？Hello. World! Next? End"]
texts += ["".join(rng.choice(["中", "文", "a", "b", " ", "\n", "\t", "🙂"]) for _ in range(rng.randrange(1, 120))) for _ in range(50)]
cases = []
for text in texts:
    for size in [1, 4, 12, 50]:
        for overlap in [0, size // 2, size]:
            for charactertext in [False, True]:
                separators = ["\n\n", "\n", "。", "！", "？", ". ", "! ", "? ", " ", ""] if charactertext else None
                splitter = env["RecursiveCharacterTextSplitter"](chunk_size=size, chunk_overlap=overlap, separators=separators)
                cases.append({"text": text, "size": size, "overlap": overlap, "charactertext": charactertext, "chunks": splitter.split_text(text)})
destination = root / "crates/poem-memory/tests/fixtures/memos-recursive-golden.json"
destination.parent.mkdir(parents=True, exist_ok=True)
destination.write_text(json.dumps(cases, ensure_ascii=False, indent=2), encoding="utf-8")
print(f"Generated {len(cases)} upstream cases")
