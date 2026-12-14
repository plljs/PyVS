"""Inventory prompt sources and distinguish archive, embedded assets and consumers.

This is an audit only. It does not modify production prompts or execute upstream
code. Compatibility recommendations are candidates, not claims of backend parity.
"""
import ast
import collections
import hashlib
import json
import re
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
UPSTREAM = {
    "gpt": Path("C:/Users/ljs/Downloads/codex-main"),
    "claude": Path("C:/Users/ljs/Downloads/claude-code-system-prompts-main"),
    "generic": Path("C:/Users/ljs/Downloads/opencode-dev"),
}
ASSETS = ROOT / "crates/poem-agent/src/builtin_prompts"
OUTPUT = ROOT / "audits/prompts/2026-10-30"


def read(path):
    return path.read_text(encoding="utf-8-sig")


def save(name, content):
    path = OUTPUT / name
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(content.encode("utf-8"))


def selected_sources():
    tree = ast.parse(read(ROOT / "scripts/sync-builtin-prompts.py"))
    claude = {
        "claude/system-prompts/" + argument.value + ".md"
        for node in ast.walk(tree)
        if isinstance(node, ast.Call) and isinstance(node.func, ast.Name) and node.func.id == "cc"
        for argument in node.args
        if isinstance(argument, ast.Constant) and isinstance(argument.value, str)
    }
    generic = {
        "generic/packages/opencode/src/session/prompt/" + variant + ".txt"
        for variant in ("default", "gemini", "kimi", "trinity", "meta")
    } | {
        "generic/packages/opencode/src/agent/prompt/" + purpose + ".txt"
        for purpose in ("compaction", "explore", "summary", "title")
    }
    gpt = {
        "gpt/codex-rs/models-manager/models.json",
        "gpt/codex-rs/models-manager/prompt.md",
        "gpt/codex-rs/prompts/templates/compact/prompt.md",
        "gpt/codex-rs/prompts/templates/review/rubric.md",
    }
    return claude | generic | gpt


def category(key):
    name = Path(key).name
    for prefix in ("tool-description", "tool-parameter", "tool-prompt", "system-prompt", "system-reminder", "agent-prompt", "data", "skill"):
        if name.startswith(prefix + "-"):
            return prefix
    if "/tool/" in key:
        return "tool-description"
    if "/command/template/" in key:
        return "command-prompt"
    if "/agent/" in key:
        return "agent-prompt"
    if name == "models.json":
        return "model-catalog-container"
    return "template-or-routing"


def recommendation(key, text):
    lower = key.lower()
    if category(key) == "data":
        return "按资料/协议接入", "这是文档、配置说明或事件 schema 等资料；应按检索、Skill 或协议用途使用，不能把全部资料当作每次请求的系统指令。"
    if category(key) == "skill":
        return "按 Skill 场景接入", "应装入对应 Skill 的资源与流程；核对脚本、资源路径和依赖。不能以不属于主系统提示词为由完全省略。"
    if any(word in lower for word in ("lean-rewrite", "variant", "minimal-mode", "concise", "compact-lean")):
        return "择一或按模式接入", "属于简洁版、变体或模式片段；可用，但需选择规则，不能与全部替代版本无条件重复启用。"
    if any(word in lower for word in ("compact", "summar", "context-management")):
        return "压缩/摘要链路适配候选", "对齐摘要输入范围、预算、已有摘要、保留尾部、用户授权、输出结构和恢复位置；不能只导入文本而不核对请求协议。"
    if "apply_patch" in lower or "apply-patch" in lower:
        return "补丁协议映射或补齐工具注册", "补丁操作含增删文件、重命名和多文件 diff，不能仅把 apply_patch 改名为 Edit。当前搜索到的 ApplyPatch 注册位于 cfg(test) 的失败兜底，不能据此认定生产可用。"
    if any(word in lower for word in ("guardian", "auto-mode", "permission", "approval", "sandbox")):
        return "权限/沙盒状态条件化", "从真实策略生成允许、询问、禁止、可否重试等片段；有模式和平台互斥，不能自行放宽权限。Guardian 的执行链尚未接通，需单独补齐。"
    if any(word in lower for word in ("plan", "build-switch")):
        return "计划模式条件化", "对接已有计划状态、允许编辑的计划文件、澄清和退出工具；只在对应模式注入，不应在执行模式长期启用只读限制。"
    if category(key).startswith("tool") or "/search_tool/" in lower:
        return "工具描述层适配候选", "将语义说明用于实际工具的 description，保留本项目真实参数 schema、返回值、权限及平台差异；目前没有按模型族接入此层。"
    if category(key) == "system-reminder":
        return "运行时事件条件化", "由实际事件或状态产生提醒，不可预先冒充事件已发生；不能因为它是条件提醒就不做接入。"
    if any(word in lower for word in ("realtime", "voice", "audio")):
        return "语音协议适配候选", "项目已有语音模块，但文本轮次、音频会话、打断及工具事件不等于上游 Realtime 协议，需核对消息结构。"
    if any(word in lower for word in ("memory", "memories", "dream")):
        return "记忆阶段适配候选", "对应读取、提取、整理、回写及来源追踪；映射本项目 MemOS/MEMORY 路径与存储协议，不能整体以已有记忆实现为理由排除。"
    if any(word in lower for word in ("artifact", "chrome", "slack", "connector", "gateway", "ultraplan", "remote")):
        return "平台能力逐项核验", "核对本项目真实服务、工具名、认证、资源 ID、发布和回执协议；模块名相似不能证明功能等价。此标签不是不可用结论。"
    if any(word in lower for word in ("agent", "worker", "coordinator", "collab", "team")):
        return "代理/协作阶段适配候选", "映射实际代理 ID、消息通道、权限继承、结束状态和结果消费；发起、等待、续跑、停止不应仅靠工具名替换。"
    return "通用适配候选", "优先保留原有职责，替换产品身份、路径、变量及真实命令；当前未逐条核验语义，不应把待审计误标为不可用。"


def main():
    archived = json.loads(read(ASSETS / "sources.json"))
    selected = selected_sources()
    dead = {
        "claude/system-prompts/agent-prompt-explore.md",
        *{"generic/packages/opencode/src/agent/prompt/" + purpose + ".txt" for purpose in ("explore", "summary", "title")},
    }
    all_sources = dict(archived)
    oc = UPSTREAM["generic"] / "packages/opencode/src"
    for path in [*oc.rglob("*.txt"), oc / "session/system.ts"]:
        relative = path.relative_to(UPSTREAM["generic"]).as_posix()
        key = "generic/" + relative
        if key not in all_sources:
            all_sources[key] = {"text": read(path)}
    records = []
    for key, entry in sorted(all_sources.items()):
        text = entry["text"]
        family, relative = key.split("/", 1)
        if key in dead:
            status = "embedded_without_consumer"
        elif key in selected:
            status = "partial_container" if key.endswith("models.json") else "runtime_selected_text"
        elif key in archived:
            status = "archive_only"
        else:
            status = "missed_import"
        disposition, reason = recommendation(key, text)
        path = UPSTREAM[family] / relative
        current = read(path) if path.exists() else None
        variables = sorted(set(re.findall(r"\$\{([A-Z][A-Z0-9_]*)", text) + re.findall(r"\{\{\s*([a-zA-Z_][a-zA-Z0-9_]*)", text)))
        records.append({
            "source": key, "absolute_source": str(path), "family": family,
            "category": category(key), "status": status,
            "archived": key in archived, "selected_for_bundle": key in selected,
            "current_matches_archive": current == text if key in archived else None,
            "characters": len(text), "template_variables": variables,
            "recommendation": disposition, "reason": reason,
            "compatibility_review": "source-level candidate; not a claim that all backend semantics match",
        })

    catalog = json.loads(read(UPSTREAM["gpt"] / "codex-rs/models-manager/models.json"))
    model_fields = []

    def walk(value, path):
        if isinstance(value, dict):
            for key, child in value.items():
                yield from walk(child, path + "/" + key)
        elif isinstance(value, list):
            for index, child in enumerate(value):
                yield from walk(child, path + "/" + str(index))
        elif isinstance(value, str) and value:
            yield path, value

    for model in catalog["models"]:
        for field, text in walk(model["model_messages"], ""):
            model_fields.append({"model": model["slug"], "field": field,
                "characters": len(text), "sha256": hashlib.sha256(text.encode()).hexdigest(),
                "used_by_current_importer": field == "/instructions_template",
                "prompt_like_text": len(text) >= 80 or "\n" in text})

    inline = []
    pattern = re.compile(r"\bdescription\s*:\s*(?:r#+\"|\")|\b[A-Z_]*(?:PROMPT|INSTRUCTIONS|DESCRIPTION)[A-Z_]*\s*:\s*&str\s*=")
    codex = UPSTREAM["gpt"] / "codex-rs"
    for path in sorted(codex.rglob("*.rs")):
        if any(part in ("tests", "target") for part in path.parts) or "test" in path.stem:
            continue
        if "src" not in path.parts:
            continue
        text = read(path)
        hits = [{"line": text.count("\n", 0, match.start()) + 1,
                 "marker": match.group(0)} for match in pattern.finditer(text)]
        if hits:
            inline.append({"source": str(path), "hits": hits,
                "status": "inline_candidate_not_handled_by_importer",
                "limit": "Lexical candidate only; includes descriptions that may be schemas or test code embedded in production files. Requires semantic extraction."})

    opencode_inline = []
    for directory in ("packages/core/src/tool", "packages/core/src/session", "packages/opencode/src/tool",
                      "packages/opencode/src/session", "packages/opencode/src/agent", "packages/llm/src"):
        for path in sorted((UPSTREAM["generic"] / directory).rglob("*.ts")):
            if "test" in path.stem:
                continue
            text = read(path)
            hits = [{"line": text.count("\n", 0, match.start()) + 1, "marker": match.group(0)}
                    for match in re.finditer(r"\bdescription\s*:\s*[`\"]|\b(?:system|prompt|instructions)\s*:\s*[`\"]", text)]
            if hits:
                opencode_inline.append({"source": str(path), "hits": hits,
                    "status": "inline_candidate_not_handled_by_importer",
                    "limit": "Lexical source candidate, including parameter descriptions; not proof that each hit is an independent prompt."})

    counts = {}
    for family in UPSTREAM:
        rows = [record for record in records if record["family"] == family]
        counts[family] = {"inventory": len(rows), "archived": sum(row["archived"] for row in rows),
                          "status": dict(collections.Counter(row["status"] for row in rows))}
    result = {"scope": "All previously archived files, all opencode src/*.txt prompts, every model_messages string field and additional Codex inline source candidates.",
              "limits": "Per-file recommendations are source-level candidates, not a full backend-equivalence proof. No row is declared unusable solely by filename.",
              "counts": counts, "sources": records, "codex_model_fields": model_fields,
              "codex_inline_candidates": inline, "opencode_inline_candidates": opencode_inline}
    save("coverage.json", json.dumps(result, ensure_ascii=False, indent=2) + "\n")
    labels = {"runtime_selected_text": "有文本消费者", "partial_container": "容器仅部分字段使用",
              "embedded_without_consumer": "已嵌入但无消费者", "archive_only": "仅归档", "missed_import": "漏采集"}
    lines = ["# 提示词来源逐文件覆盖清单", "", "本表区分文本接入与功能可用。可用性建议是适配候选，不代表逐条后端验证已完成。", "",
             "| 来源 | 当前状态 | 建议用途 | 理由 |", "|---|---|---|---|"]
    for record in records:
        lines.append(f"| `{record['source']}` | {labels[record['status']]} | {record['recommendation']} | {record['reason']} |")
    save("coverage.md", "\n".join(lines) + "\n")
    print(json.dumps({"counts": counts, "codex_model_string_fields": len(model_fields),
                      "model_prompt_like_fields": sum(field["prompt_like_text"] for field in model_fields),
                      "selected_model_fields": sum(field["used_by_current_importer"] for field in model_fields),
                      "inline_candidate_files": len(inline),
                      "opencode_inline_candidate_files": len(opencode_inline),
                      "changed_archived_sources": sum(record["current_matches_archive"] is False for record in records)}, ensure_ascii=True))


if __name__ == "__main__":
    main()
