"""Execute upstream agent classes without importing its external providers."""
import ast
import copy
import hashlib
import json
from pathlib import Path
from types import SimpleNamespace

upstream = Path(r"C:\Users\ljs\Downloads\MemOS-main\src\memos")
agent_source = (upstream / "mem_agent/deepsearch_agent.py").read_text(encoding="utf-8")
prompt_source = (upstream / "templates/mem_agent_prompts.py").read_text(encoding="utf-8")
namespace = {"json": json, "re": __import__("re"), "BaseMemAgent": object,
             "logger": SimpleNamespace(info=lambda *a: None, error=lambda *a: None,
                                       warning=lambda *a: None)}
exec(compile(prompt_source, "upstream-prompts", "exec"), namespace)
tree = ast.parse(agent_source)
tree.body = [ast.ImportFrom(module="__future__", names=[ast.alias(name="annotations")], level=0)] + [
    node for node in tree.body if isinstance(node, ast.ClassDef)]
exec(compile(ast.fix_missing_locations(tree), "upstream-agent", "exec"), namespace)

def memory(text, sources=None):
    return {"memory": text, "metadata": {"sources": sources or []}}

cases = [
    dict(name="sufficient", responses=[" standalone ", '{"status":"sufficient"}'],
         batches=[[memory("fact"), memory(" fact "), memory("")]], history=[str(i) for i in range(7)]),
    dict(name="missing_then_raw", responses=["rewritten", '{"status":"missing_info","new_search_query":"specific"}',
         'prefix {"status":"needs_raw"} suffix'], batches=[[memory("summary")], [memory("raw summary", [
         dict(type="chat", chat_time="2026-10-16", role="user", content="original"),
         dict(type="file", content="skip")])]]),
    dict(name="rewrite_and_reflect_errors", responses=[{"error":"rewrite"}, {"error":"reflection"}],
         batches=[[memory("fact")]]),
    dict(name="reflection_malformed", responses=["q", "not json"], batches=[[memory("fact")]]),
    dict(name="empty_retry", responses=["rewritten"], batches=[[], []]),
    dict(name="missing_fallback", responses=["q", '{"status":"missing_info","missing_entities":["A","B","C","D"]}',
         '{"status":"sufficient"}'], batches=[[memory("one")], [memory("two")]]),
    dict(name="unicode_context_answer", responses=["q", '```JSON\n{"status":"sufficient"}\n```', " answer "],
         batches=[[memory("兰" * 205)]], generated_answer=True),
    dict(name="raw_answer_uses_original_context", responses=["q", '{"status":"needs_raw"}', "answer"],
         batches=[[memory("summary", [dict(type="chat", chat_time="t", role="user", content="raw")])]],
         generated_answer=True),
    dict(name="final_failure_and_history", responses=["q", '{"status":"sufficient"}', {"error":"final"}],
         batches=[[memory("fact")]], history=["user's words", "line\nbreak"], generated_answer=True),
]
for case in cases:
    case.setdefault("query", "original {context}")
    case.setdefault("history", [])
    case.setdefault("generated_answer", False)
    case.setdefault("max_iterations", 3)
    responses = iter(copy.deepcopy(case["responses"]))
    batches = iter(copy.deepcopy(case["batches"]))
    prompts, searches = [], []
    class Model:
        def generate(self, messages):
            prompts.append(messages[0]["content"])
            response = next(responses)
            if isinstance(response, dict):
                raise RuntimeError(response["error"])
            return response
    class Retriever:
        def search(self, query, **kwargs):
            searches.append(query)
            return [SimpleNamespace(memory=item["memory"], metadata=SimpleNamespace(sources=[
                SimpleNamespace(**source) for source in item["metadata"]["sources"]]))
                for item in next(batches)]
    config = SimpleNamespace(max_iterations=case["max_iterations"], timeout=30)
    agent = namespace["DeepSearchMemAgent"](Model(), Retriever(), config)
    result = agent.run(case["query"], history=case["history"], generated_answer=case["generated_answer"])
    case["expected"] = {"prompts": prompts, "searches": searches,
                        "answer": result if isinstance(result, str) else None,
                        "memories": None if isinstance(result, str) else [item.memory for item in result]}
output = {"source_sha256": hashlib.sha256(agent_source.encode()).hexdigest(), "cases": cases}
target = Path("crates/poem-memory/tests/fixtures/deepsearch_agent_reference.json")
target.parent.mkdir(parents=True, exist_ok=True)
target.write_text(json.dumps(output, ensure_ascii=False, indent=2), encoding="utf-8")
print(f"Generated {len(cases)} upstream agent cases: {target}")
