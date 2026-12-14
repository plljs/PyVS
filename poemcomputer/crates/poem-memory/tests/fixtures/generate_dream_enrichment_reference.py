"""Generate Dream heuristic cases by executing the unmodified upstream module."""
import copy
import importlib.util
import json
import pathlib
import sys
from types import SimpleNamespace

path = pathlib.Path(sys.argv[1]) / "src/memos/dream/enrichment.py"
spec = importlib.util.spec_from_file_location("dream_enrichment_reference", path)
module = importlib.util.module_from_spec(spec)
spec.loader.exec_module(module)

def item(text="User plans Dream v1.", **metadata):
    return {"memory": text, "metadata": {"session_id": "s1", "project_id": "p1", "sources": [{"role": "user", "content": text}], **metadata}}

cases = []
for text in ["Can we make the Dream plan use plugins?", "你刚才说错了，我不是要展开 memory_ids。", "你的回答不对，我说的是 Context summary。", "你没有理解我的意思，我要默认关闭。", "Your answer is wrong; context recall should be gated.", "You misunderstood me: do not expand the raw memories.", "其实是我想用 Context summary 做背景。", "不对称的设计会引入噪声。", "这不是为了生成漂亮反思，而是为了提升 search。", "Actually, I want Context recall to be gated.", "I mean the search path should return summaries.", "How can I proceed？", "Whatsoever is not a question keyword."]:
    cases.append({"name": text, "items": [item(text)]})
cases += [
    {"name": "session_fallback", "items": [item(project_id=None, session_id="s2")]},
    {"name": "default_session", "items": [item(project_id=None, session_id="default_session")]},
    {"name": "context_fallback", "items": [item(project_id=None, session_id=None)], "context": {"project_id": "context-project", "session_id": "context-session"}},
    {"name": "batch_chunks", "items": [item("chunk one", internal_info={"ingest_batch_id": "ingest-1", "chunk_index": 0, "chunk_total": 2}), item("chunk two", internal_info={"ingest_batch_id": "ingest-1", "chunk_index": 1, "chunk_total": 2})]},
    {"name": "mixed_batches", "items": [item("chunk one", internal_info={"ingest_batch_id": "ingest-1", "chunk_index": 0}), item("chunk two", internal_info={"ingest_batch_id": "ingest-2", "chunk_index": 1})]},
    {"name": "source_file_chunk", "items": [item(sources={"role": "user", "content": "Which chapter?", "file_info": {"chunk_total": 3, "chunk_index": 0, "ingest_batch_id": "file-batch"}})]},
    {"name": "assistant_does_not_override_user", "items": [item(sources=[{"role": "user", "content": "Everything works."}, {"role": "assistant", "content": "You misunderstood. Why?"}])]},
    {"name": "preserve", "items": [item("Your answer is wrong", internal_info={"dream": {"weak_context_id": None, "context_hint": "Existing", "signals": {"has_correction": False}, "salience": {"unresolved": True, "has_feedback": False}}})]},
    {"name": "overwrite", "overwrite": True, "items": [item("Your answer is wrong", internal_info={"dream": {"signals": {"has_correction": False}, "salience": {"has_feedback": False}}})]},
    {"name": "non_object_internal", "items": [item(internal_info='{"preserved": false}')]},
    {"name": "disabled", "enabled": False, "items": [item()]},
    {"name": "fast", "mode": "fast", "items": [item()]},
]
for case in cases:
    original = copy.deepcopy(case["items"])
    items = [SimpleNamespace(memory=i["memory"], metadata=SimpleNamespace(**i["metadata"])) for i in original]
    context = SimpleNamespace(**case.get("context", {}))
    module.DreamHeuristicEnricher(enabled=case.get("enabled", True), overwrite=case.get("overwrite", False)).enrich_items(items=items, user_context=context, extract_mode=case.get("mode", "fine"))
    case["expected"] = [{"memory": i.memory, "metadata": vars(i.metadata)} for i in items]
pathlib.Path(__file__).with_name("dream_enrichment_reference.json").write_bytes((json.dumps(cases, ensure_ascii=False, indent=2) + "\n").encode("utf-8"))
