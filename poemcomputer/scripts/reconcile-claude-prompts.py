"""Reconcile the supplied Claude snapshot with the embedded source catalog.

Counts source files, historical change records, excluded blocks and consumer states
separately. No upstream code is executed; historical bullets are not prompts.
"""
import argparse
from collections import Counter
import hashlib
import json
from pathlib import Path
import re

ROOT = Path(__file__).resolve().parents[1]
DEST = ROOT / "audits/prompts/2026-10-30"


def reconcile(source, fragments):
    catalog = {item["id"]: item for item in fragments if item["family"] == "claude"}
    files, missing, mismatched = [], [], []
    for path in sorted((source / "system-prompts").rglob("*.md")):
        relative = path.relative_to(source).as_posix()
        key = "claude/" + relative
        text = path.read_text(encoding="utf-8-sig")
        digest = hashlib.sha256(text.encode()).hexdigest()
        entry = catalog.get(key)
        if entry is None:
            missing.append(relative)
        elif digest != entry["sha256"]:
            mismatched.append(relative)
        files.append({"file": relative, "catalog_id": key, "normalized_sha256": digest,
                      "bytes_on_disk": path.stat().st_size,
                      "status": entry["status"] if entry else "missing",
                      "kind": entry["kind"] if entry else None,
                      "target": entry["target"] if entry else None,
                      "gates": entry.get("gates", []) if entry else [],
                      "excluded_block_count": len(entry.get("excluded_segments", [])) if entry else 0})
    expected = {item["catalog_id"] for item in files}
    unexpected = sorted(set(catalog) - expected)
    other_files = [path.relative_to(source).as_posix() for path in sorted(source.rglob("*"))
                   if path.is_file() and ".git" not in path.relative_to(source).parts
                   and path.relative_to(source).as_posix() not in {item["file"] for item in files}]
    changelog = (source / "CHANGELOG.md").read_text(encoding="utf-8-sig")
    return {"scope": "Supplied local snapshot only; source inventory is not an activation claim.",
            "source": str(source.resolve()), "prompt_files": len(files),
            "catalog_claude_entries": len(catalog), "status_counts": dict(Counter(item["status"] for item in files)),
            "prefix_counts": dict(Counter(item["file"].split("/")[-1].split("-", 1)[0] for item in files)),
            "historical_versions": len(re.findall(r"^# \[", changelog, re.M)),
            "historical_change_bullets": len(re.findall(r"^- ", changelog, re.M)),
            "historical_new_bullets": len(re.findall(r"^- \*\*NEW:\*\*", changelog, re.M)),
            "historical_removed_bullets": len(re.findall(r"^- \*\*REMOVED:\*\*", changelog, re.M)),
            "missing_prompt_files": missing, "content_hash_mismatches": mismatched,
            "catalog_entries_without_current_prompt_file": unexpected,
            "other_repository_files": other_files, "files": files}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--source", type=Path, required=True)
    args = parser.parse_args()
    fragments = json.loads((ROOT / "crates/poem-gui/resources/data/builtin_prompts/catalog.json").read_text(encoding="utf-8"))["fragments"]
    result = reconcile(args.source, fragments)
    DEST.mkdir(parents=True, exist_ok=True)
    (DEST / "claude-source-reconciliation.json").write_text(json.dumps(result, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
    counts = result["status_counts"]
    lines = ["# Claude 来源数量对账", "", f"核对本地快照：`{result['source']}`。", "",
             "| 统计对象 | 数量 | 含义 |", "| --- | ---: | --- |",
             f"| 当前 system-prompts Markdown 文件 | {result['prompt_files']} | 每个文件对应一个来源 ID |",
             f"| Claude 目录登记 | {result['catalog_claude_entries']} | 完整保留原文，不能等同全部自动启用 |",
             f"| baseline | {counts.get('baseline', 0)} | 编入默认或专用 bundle 的来源 |",
             f"| conditional | {counts.get('conditional', 0)} | 有条件消费入口；含按需准备，不保证单次触发 |",
             f"| reference | {counts.get('reference', 0)} | 仅显式读取，尚不等于功能适配完成 |",
             f"| 历史版本标题 | {result['historical_versions']} | CHANGELOG 中版本记录 |",
             f"| 历史变更条目 | {result['historical_change_bullets']} | 同一提示词可跨版本重复出现，且含删除及多条合并描述 |",
             f"| 其中 NEW / REMOVED 条目 | {result['historical_new_bullets']} / {result['historical_removed_bullets']} | 是变更条目数，不是当前有效文件数 |",
             f"| 其他仓库文件 | {len(result['other_repository_files'])} | README、CHANGELOG、许可证和维护脚本等，详见 JSON |", "",
             f"缺失文件：{len(result['missing_prompt_files'])}；内容哈希不符：{len(result['content_hash_mismatches'])}；无当前源文件的目录条目：{len(result['catalog_entries_without_current_prompt_file'])}。",
             "", "此前‘只有几百条’对应已接入或有条件适配的范围，不能代表源文件总数。当前源文件已逐项登记，但 reference 的实际消费者仍需补齐。把 CHANGELOG 历史条目、变量或段落计作片段会得到不同总数；不能用这些数量宣称当前独立提示词有遗漏或已全部生效。",
             "", "完整逐文件状态、SHA-256、条件和排除块数量见 claude-source-reconciliation.json；逐块原因和变量见 completion.json 与 catalog.json。哈希按 UTF-8 去 BOM、统一换行后的全文计算，和目录生成器一致。"]
    (DEST / "CLAUDE_SOURCE_RECONCILIATION.md").write_text("\n".join(lines) + "\n", encoding="utf-8")
    print(json.dumps({key: value for key, value in result.items() if key != "files"}, ensure_ascii=False))
    if result["missing_prompt_files"] or result["content_hash_mismatches"] or result["catalog_entries_without_current_prompt_file"]:
        raise SystemExit(1)


if __name__ == "__main__":
    main()
