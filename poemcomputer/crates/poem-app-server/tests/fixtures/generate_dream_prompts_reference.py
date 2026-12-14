"""Generate exact Dream prompt expectations with upstream Python str.format."""
import ast
import json
import pathlib
import sys

upstream = pathlib.Path(sys.argv[1]) / "src/memos/dream/prompts"
cases = {
    "motive": {"memories_block": '用户原文 {max_motives}\r\n{"key": "value"}', "max_motives": "3"},
    "reasoning": {
        "motive_description": "用户的问题 {source_memories_block}",
        "source_memories_block": "[source] 第一行\r\n第二行",
        "related_memories_block": '[related] {"raw": true}\nOther memory',
    },
    "context_binding": {"memories_block": 'ID: m1 (memory; real_ids=[\'uuid-1\'])\r\n- real_id=uuid-1: 用户原文 {contexts}'},
    "context_summary": {"existing_key":"Existing label", "existing_memory":"Original context\r\n原文", "memories_block":"- [m1] A new fact {key}"},
}
result = {}
for name, values in cases.items():
    source = (upstream / f"{name}_prompt.py").read_text(encoding="utf-8")
    tree = ast.parse(source)
    prompt = next(ast.literal_eval(node.value) for node in tree.body if isinstance(node, ast.Assign))
    if name.startswith("context_"):
        (pathlib.Path(__file__).parents[2] / "src/dream_prompts" / f"{name}_prompt.txt").write_bytes(prompt.encode("utf-8"))
    result[name] = {"values": values, "expected": prompt.format(**values)}
pathlib.Path(__file__).with_name("dream_prompts_reference.json").write_bytes(
    (json.dumps(result, ensure_ascii=False, indent=2) + "\n").encode("utf-8")
)
