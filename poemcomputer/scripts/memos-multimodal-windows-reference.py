"""Execute unchanged upstream window methods with provider/data-model stubs."""
import ast
import concurrent.futures
import copy
import hashlib
import json
import re
import sys
import uuid
from contextlib import nullcontext
from pathlib import Path
from types import SimpleNamespace

if sys.version_info < (3, 10):
    raise RuntimeError("MemOS requires Python >=3.10; zip(strict=True) must execute natively")

root = Path(r"C:\Users\ljs\Downloads\MemOS-main\src\memos")
source = (root / "mem_reader/multi_modal_struct.py").read_text(encoding="utf-8")
simple_source = (root / "mem_reader/simple_struct.py").read_text(encoding="utf-8")
base_source = (root / "mem_reader/read_multi_modal/base.py").read_text(encoding="utf-8")
class Metadata(SimpleNamespace):
    def __getattr__(self, name):
        return None
class Item:
    def __init__(self, memory, metadata, id=None):
        self.memory, self.metadata, self.id = memory, metadata, id or str(uuid.uuid4())

ns = dict(concurrent=concurrent, uuid=uuid, re=re, TextualMemoryItem=Item,
          TreeNodeTextualMemoryMetadata=Metadata, timed_stage=lambda *a, **k: nullcontext(),
          logger=SimpleNamespace(error=lambda *a, **k: None, warning=lambda *a, **k: None))
def execute(nodes):
    tree = ast.Module(body=[ast.ImportFrom(module="__future__", names=[ast.alias(name="annotations")], level=0)] + nodes, type_ignores=[])
    exec(compile(ast.fix_missing_locations(tree), "unchanged-upstream", "exec"), ns)
execute([node for node in ast.parse(base_source).body if isinstance(node, ast.FunctionDef) and node.name == "_derive_key"])
ns["derive_key"] = ns["_derive_key"]
simple = next(node for node in ast.parse(simple_source).body if isinstance(node, ast.ClassDef) and node.name == "SimpleStructMemReader")
simple.body = [node for node in simple.body if isinstance(node, ast.FunctionDef) and node.name == "_make_memory_item"]
simple.bases = []
execute([simple])
cls = next(node for node in ast.parse(source).body if isinstance(node, ast.ClassDef))
selected = {"_embed_memory_items", "_split_large_memory_item", "_concat_multi_modal_memories", "_build_window_from_items", "_expand_multimodal_messages", "_is_file_url_only_item"}
cls.body = [node for node in cls.body if isinstance(node, ast.FunctionDef) and node.name in selected]
execute([cls])

fields = ["user_id", "session_id", "memory_type", "status", "tags", "key", "embedding", "sources", "background", "confidence", "type", "info", "file_ids", "manager_user_id", "project_id", "internal_info"]
def normalize(item):
    return dict(memory=item.memory, metadata={field: getattr(item.metadata, field, None) for field in fields})
def item(text, **metadata):
    return dict(memory=text, metadata=dict(user_id="u", session_id="s", info={"origin":"first"}, memory_type="UserMemory", key="original", tags=["original"], sources=[{"type":"chat","role":"user","content":text}], **metadata))

cases = [
    dict(name="empty", items=[]),
    dict(name="single_preserves", items=[item("a", file_ids=["f"], internal_info={"batch":"kept"})]),
    dict(name="mixed_roles_files_scope", items=[item("a", file_ids=["f","f"], manager_user_id="m", project_id="p"), item("b")]),
    dict(name="whole_item_overlap", items=[item("abc"),item("de"),item("f")], maximum=6, overlap=3),
    dict(name="negative_overlap", items=[item("ab"),item("cd"),item("ef")], maximum=4, overlap=-1),
    dict(name="split_metadata", items=[item("abcdef", internal_info={"ingest_batch_id":"b1","retained":1}, file_ids=["f"], manager_user_id="m")], maximum=3, chunks=["ab"," ","cd","ef"]),
    dict(name="chunk_failure_original", items=[item("abcdef")], maximum=2, chunk_failure=True),
    dict(name="blank_windows", items=[item(" "),item("")]),
    dict(name="batch_fallback", items=[item("a"),item("b")], embed_responses=[{"error":True}, [[3.,4.]]]),
    dict(name="short_batch_partial_then_failure", items=[item("a"),item("b")], maximum=2, overlap=0, embed_responses=[[[1.,2.]], {"error":True}, [[5.,6.]]]),
    dict(name="extra_batch_falls_back", items=[item("a")], embed_responses=[[[1.,2.],[9.,9.]], [[5.,6.]]]),
    dict(name="unicode_key", items=[item("兰花。第二句"),item("\n问?")]),
]
cases[2]["items"][1]["metadata"].update(sources=[{"type":"chat","role":"assistant","content":"b"}], file_ids=["g","f"], manager_user_id="other", internal_info={"ingest_batch_id":"one"})
for case in cases:
    case.setdefault("maximum", 1024)
    case.setdefault("overlap",200)
    case.setdefault("chunks",[])
    calls = []
    responses = iter(copy.deepcopy(case.get("embed_responses",[])))
    class Embedder:
        def embed(self, texts):
            calls.append(texts)
            response = next(responses, [[float(len(text)),1.] for text in texts])
            if isinstance(response,dict): raise RuntimeError("fixture failure")
            return response
    class Chunker:
        def chunk(self,text):
            if case.get("chunk_failure"): raise RuntimeError("fixture chunk failure")
            return case["chunks"]
    reader = ns["MultiModalStructMemReader"].__new__(ns["MultiModalStructMemReader"])
    reader.embedder,reader.chunker,reader.chat_window_max_tokens = Embedder(),Chunker(),1024
    reader._count_tokens = len
    inputs = [Item(entry["memory"],Metadata(**copy.deepcopy(entry["metadata"]))) for entry in case["items"]]
    result = reader._concat_multi_modal_memories(inputs,max_tokens=case["maximum"],overlap=case["overlap"])
    case["expected"] = [normalize(entry) for entry in result]
    case["calls"] = calls

expansions = [
    [dict(role="user", message_id="id", content=[dict(type="text",text="hi"),dict(type="image_url",image_url={"url":"https://x"}),dict(type="file",file={"file_data":"https://f"}),dict(type="text",text=" "),dict(type="input_audio"),True,None])],
    ["document",7,dict(role="assistant",content="plain"),dict(role="user",content=[])],
]
result = dict(source_sha256=hashlib.sha256(source.encode()).hexdigest(),cases=cases,expansions=[dict(input=case,expected=ns["MultiModalStructMemReader"]._expand_multimodal_messages(case)) for case in expansions])
target = Path("crates/poem-memory/tests/fixtures/multimodal_windows_reference.json")
target.write_text(json.dumps(result,ensure_ascii=False,indent=2),encoding="utf-8")
print(f"Generated {len(cases)} aggregation cases and {len(expansions)} message expansion cases")
