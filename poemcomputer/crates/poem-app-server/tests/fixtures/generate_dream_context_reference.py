"""Execute the upstream context implementation using only standard-library fakes."""
import ast
import json
import pathlib
import sys
import types

root = pathlib.Path(sys.argv[1]) / "src/memos/dream"
module = types.ModuleType("dream_context_reference")
sys.modules[module.__name__] = module
for name in ("context_binding", "context_summary"):
    tree = ast.parse((root / f"prompts/{name}_prompt.py").read_text(encoding="utf-8"))
    for node in tree.body:
        if isinstance(node, ast.Assign):
            module.__dict__[node.targets[0].id] = ast.literal_eval(node.value)
module.DREAM_INTERNAL_INFO_KEY = "dream"
tree = ast.parse((root / "contextualization.py").read_text(encoding="utf-8"))
tree.body = [node for node in tree.body if not (isinstance(node, ast.ImportFrom) and (node.module or "").startswith("memos."))]
exec(compile(tree, str(root / "contextualization.py"), "exec"), module.__dict__)

def node(id, weak=None):
    return {"id": id, "memory": "Memory " + id + " about Dream Context.", "metadata": {
        "memory_type": "LongTermMemory", "status": "activated", "created_at": "2026-05-18T00:00:0" + id[-1],
        "internal_info": {"dream": {"weak_context_id": weak} if weak else {}}}}

class Graph:
    def __init__(self, nodes):
        self.nodes = {n["id"]: n for n in nodes}
        self.added = []
    def get_nodes(self, ids, **kwargs):
        return [self.nodes[id] for id in ids if id in self.nodes]
    def get_by_metadata(self, *args, **kwargs):
        return [id for id, n in self.nodes.items() if n["metadata"].get("memory_type") == "Context"]
    def add_node(self, id, memory, metadata, **kwargs):
        self.added.append({"id": id, "memory": memory, "metadata": metadata})
class LLM:
    def __init__(self, responses): self.responses, self.prompts = iter(responses), []
    def generate(self, messages):
        self.prompts.append(messages[0]["content"])
        response = next(self.responses)
        if response == "ERROR": raise ValueError("fixture failure")
        return response

existing = {"id": "ctx_existing", "memory": "Old summary", "metadata": {
    "memory_type": "Context", "status": "activated", "key": "Old Context", "created_at": "2026-05-17T00:00:00",
    "internal_info": json.dumps({"dream": {"kind": "context", "memory_ids": ["uuid-alpha-1", "old"], "weak_context_ids": ["session:s1"]}})}}
summary = json.dumps({"key": "Summary Key", "memory": "Summary text", "confidence": 0.8})
binding = json.dumps({"contexts": [{"key": "Dream Design", "ids": ["m1", "m3"], "confidence": 0.88}], "unassigned_ids": ["m2"]})
scenarios = [
    {"name": "short_ids", "nodes": [node("uuid-alpha-1", "session:s1"), node("uuid-beta-2", "session:s1"), node("uuid-alpha-3", "session:s1")], "responses": [binding, "```\n" + summary + "\n```"]},
    {"name": "overlap_update", "nodes": [node("uuid-alpha-1", "session:s1"), node("uuid-beta-2", "session:s1"), node("uuid-alpha-3", "session:s1"), existing], "responses": [binding, summary]},
    {"name": "batch_fallback", "nodes": [node("chunk-1", "batch:file-1"), node("chunk-2", "batch:file-1")], "responses": [], "binding_llm_enabled": False, "summary_llm_enabled": False},
    {"name": "weak_skipped", "nodes": [node("m1", "project:memos"), node("m2", "project:memos")], "responses": [], "binding_llm_enabled": False},
    {"name": "unbound_empty", "nodes": [node("m1"), node("m2")], "responses": ["{}"]},
    {"name": "invalid_ids", "nodes": [node("m1"), node("m2")], "responses": [json.dumps({"contexts": [{"ids": ["m1", "unknown"], "confidence": 1.0}]})]},
    {"name": "low_confidence", "nodes": [node("m1"), node("m2")], "responses": [json.dumps({"contexts": [{"ids": ["m1", "m2"], "confidence": 0.6}]})]},
    {"name": "binding_failure_batch", "nodes": [node("chunk-1", "batch:file-1"), node("chunk-2", "batch:file-1")], "responses": ["ERROR"], "summary_llm_enabled": False},
    {"name": "summary_failure", "nodes": [node("m1"), node("m2")], "responses": [json.dumps({"contexts": [{"key": "Proposed", "ids": ["m1", "m2"], "confidence": "0.7"}]}), "ERROR"]},
    {"name": "singleton", "nodes": [node("m1", "batch:file-1")], "responses": []},
]
scenarios[0]["nodes"][0]["metadata"]["key"] = "Concrete project"
scenarios[0]["nodes"][0]["metadata"]["internal_info"]["dream"].update({
    "context_hint": "用户的项目", "goal_hint": "Finish implementation", "entity_hints": ["O'Reilly", "中文"],
    "salience": {"has_feedback": True, "unresolved": True, "emotional": "0.3333"}})
for case in scenarios:
    graph = Graph(case["nodes"])
    llm = LLM(case["responses"])
    options = {key: case[key] for key in ("binding_llm_enabled", "summary_llm_enabled") if key in case}
    runtime = module.DreamContextualizer(enabled=True, **options)
    runtime.bind_context({"shared": {"graph_db": graph, "llm": llm}})
    case["pending"] = [n["id"] for n in case["nodes"] if n["metadata"].get("memory_type") != "Context"]
    report = runtime.run(signal_snapshot=types.SimpleNamespace(pending_memory_ids=case["pending"]), text_mem=None, cube_id="cube")
    case["expected_report"] = report.model_dump()
    for event in case["expected_report"]["contexts"]:
        if event["context_id"] != "ctx_existing": event["context_id"] = "<new>"
    case["expected_prompts"] = llm.prompts
    case["expected_nodes"] = graph.added
    for n in case["expected_nodes"]:
        if n["id"] != "ctx_existing": n["id"] = "<new>"
        n["metadata"].pop("updated_at", None)
        if n["metadata"].get("created_at") != "2026-05-17T00:00:00": n["metadata"].pop("created_at", None)

pathlib.Path(__file__).with_name("dream_context_reference.json").write_bytes((json.dumps(scenarios, ensure_ascii=False, indent=2) + "\n").encode("utf-8"))
