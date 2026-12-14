"""Execute actual upstream preference methods without optional provider imports.

AST extraction only removes module imports; the two complete class definitions
and inherited method bodies run unmodified against injected recording components.
"""
import ast
import hashlib
import json
import sys
from pathlib import Path

root = Path(sys.argv[1]) / "src/memos"
namespace = {"BaseTextMemory": object}
sources = {}
for relative, name in [
    ("memories/textual/preference.py", "PreferenceTextMemory"),
    ("memories/textual/simple_preference.py", "SimplePreferenceTextMemory"),
]:
    raw = (root / relative).read_bytes()
    sources[relative] = hashlib.sha256(raw).hexdigest()
    tree = ast.parse(raw)
    definition = next(node for node in tree.body if isinstance(node, ast.ClassDef) and node.name == name)
    module = ast.Module(body=[ast.ImportFrom(module="__future__", names=[ast.alias(name="annotations")], level=0), definition], type_ignores=[])
    exec(compile(ast.fix_missing_locations(module), relative, "exec"), namespace)

events = []
class Extractor:
    def extract(self, messages, kind, info, **kwargs):
        events.append({"operation": "extract", "messages": messages, "kind": kind, "info": info, "max_workers": kwargs["max_workers"]})
        return ["extracted"]
class Adder:
    def add(self, memories):
        events.append({"operation": "add", "memories": memories})
        return ["merged-existing-id"]
class Retriever:
    def retrieve(self, query, top_k, info, search_filter):
        events.append({"operation": "retrieve", "query": query, "top_k": top_k, "info": info, "filter": dict(search_filter)})
        return []

cls = namespace["SimplePreferenceTextMemory"]
base = namespace["PreferenceTextMemory"]
dependencies = [object(), object(), object(), object(), Extractor(), Adder(), Retriever()]
memory = cls(*dependencies)
assert all(getattr(memory, key) is value for key, value in zip(
    ["extractor_llm", "vector_db", "embedder", "reranker", "extractor", "adder", "retriever"], dependencies))
assert all(getattr(cls, name) is getattr(base, name) for name in ["get_memory", "search", "add", "update"])
memory.get_memory([[{"role": "user", "content": "tea"}]], "conversation", {"user_id": "alice"}, max_workers=3)
assert memory.add([{"id": "original-id", "memory": "tea"}]) == ["merged-existing-id"]
for search_filter in [None, [], {"topic": "tea", "status": "deleted"}]:
    memory.search("tea", 2, {"user_id": "alice"}, search_filter)
try:
    memory.update("id", {})
except NotImplementedError:
    pass
else:
    raise AssertionError("upstream update must remain unsupported")
registries = {}
for relative, name in [("configs/memory.py", "MemoryConfigFactory"), ("memories/factory.py", "MemoryFactory")]:
    raw = (root / relative).read_bytes()
    sources[relative] = hashlib.sha256(raw).hexdigest()
    definition = next(node for node in ast.parse(raw).body if isinstance(node, ast.ClassDef) and node.name == name)
    registry = next(node.value for node in definition.body if isinstance(node, ast.AnnAssign) and isinstance(node.target, ast.Name) and node.target.id == "backend_to_class")
    registries[name] = [key.value for key in registry.keys]
output = {"sources_sha256": sources, "injected_dependencies": 7, "inherits_operations": True,
          "upstream_simple_has_config": hasattr(memory, "config"),
          "config_factory_registers_simple": "simple_pref_text" in registries["MemoryConfigFactory"],
          "memory_factory_registers_simple": "simple_pref_text" in registries["MemoryFactory"], "events": events}
destination = Path(sys.argv[2])
destination.write_text(json.dumps(output, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")
print(f"Wrote {destination}: {len(events)} upstream calls")
