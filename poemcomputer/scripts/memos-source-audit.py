"""Read-only source audit. Candidate mappings are NOT claims of behavioral parity.

Run: python scripts/memos-source-audit.py --upstream C:/Users/ljs/Downloads/MemOS-main
Only writes inventory artifacts under docs/memos-migration/audit-20261015.
Uses stdlib and does not import/execute upstream modules or read credentials.
"""
import argparse
import ast
import collections
import hashlib
import json
from pathlib import Path
import re

ROOT = Path(__file__).resolve().parents[1]
OUT = ROOT / 'docs/memos-migration/audit-20261015'

# Reviewed component-level correspondences; a family correspondence deliberately
# remains a candidate when no file-specific behavioral mapping has been reviewed.
FAMILIES = {
    'api': ['poem-app-server/src/memory_api.rs', 'poem-app-server/src/http_memory_api.rs', 'poem-app-server/src/http_server.rs', 'poem-app-server/src/memos_admin_api.rs'],
    'chunkers': ['poem-memory/src/memos_chunker_factory.rs', 'poem-memory/src/memos_chunker.rs', 'poem-memory/src/memos_recursive_chunker.rs', 'poem-memory/src/memos_sentence_chunker.rs'],
    'configs': ['poem-config/src/memos_cube_config.rs', 'poem-config/src/memos_os_config.rs'],
    'context': [],
    'dream': ['poem-memory/src/memos_dream.rs'],
    'embedders': ['poem-api/src/memos_embedder.rs', 'poem-config/src/memory_vector.rs'],
    'extras': [],
    'graph_dbs': ['poem-config/src/memos_graph_config.rs', 'poem-db/src/memory_graph.rs'],
    'llms': ['poem-config/src/memos_llm.rs', 'poem-cli/src/memos_llm_factory.rs', 'poem-cli/src/memos_openai_runtime.rs', 'poem-cli/src/memos_ollama_runtime.rs'],
    'mem_agent': ['poem-memory/src/memos_agent.rs', 'poem-app-server/src/memory_agent_api.rs'],
    'mem_chat': ['poem-memory/src/memos_chat.rs', 'poem-app-server/src/memory_agent_api.rs'],
    'mem_cube': ['poem-memory/src/memos_cube.rs', 'poem-config/src/memos_cube_config.rs'],
    'mem_feedback': ['poem-memory/src/memos_feedback.rs', 'poem-memory/src/memos_preference_trace.rs', 'poem-app-server/src/memory_api.rs'],
    'mem_os': ['poem-cli/src/memos_os_runtime.rs', 'poem-cli/src/memos_service_runtime.rs', 'poem-cli/src/runtime.rs'],
    'mem_reader': ['poem-cli/src/memos_reader_factory.rs', 'poem-cli/src/memos_reader_runtime.rs', 'poem-memory/src/memos_reader.rs'],
    'mem_scheduler': ['poem-memory/src/memos_scheduler.rs', 'poem-memory/src/memos_scheduler_orchestrator.rs', 'poem-cli/src/memos_scheduler_runtime.rs', 'poem-cli/src/memos_scheduler_api.rs', 'poem-memory/src/memos_scheduler_parity.rs'],
    'mem_user': ['poem-config/src/memos_user_config.rs', 'poem-db/src/memos_users.rs'],
    'memories': ['poem-memory/src/memos.rs', 'poem-memory/src/memos_cube.rs'],
    'memos_tools': ['poem-memory/src/memos_singleton.rs'],
    'multi_mem_cube': ['poem-memory/src/memos_cube.rs'],
    'parsers': ['poem-memory/src/memos_file_content.rs', 'poem-memory/src/memos_file_source.rs'],
    'plugins': [],
    'reranker': ['poem-memory/src/memos_reranker.rs', 'poem-config/src/memos_reranker_config.rs'],
    'search': ['poem-app-server/src/memory_api.rs', 'poem-memory/src/memos_memory_selection.rs'],
    'templates': [],
    'types': ['poem-memory/src/memos.rs', 'poem-memory/src/memos_source_units.rs'],
    'vec_dbs': ['poem-api/src/memos_qdrant.rs', 'poem-api/src/memos_milvus.rs', 'poem-config/src/memos_vector_config.rs'],
}
EXACT = {
    'mem_reader/simple_struct.py': ['poem-memory/src/memos_simple_chat.rs', 'poem-cli/src/memos_reader_factory.rs', 'poem-cli/src/memos_reader_runtime.rs'],
    'mem_reader/strategy_struct.py': ['poem-memory/src/memos_strategy_chat.rs', 'poem-cli/src/memos_reader_factory.rs'],
    'mem_reader/multi_modal_struct.py': ['poem-memory/src/memos_multimodal_dispatch.rs', 'poem-cli/src/memos_reader_runtime.rs'],
    'memories/textual/item.py': ['poem-memory/src/memos.rs', 'poem-memory/src/memos_item_metadata.rs', 'poem-memory/src/memos_source_units.rs'],
    'memories/activation/kv.py': ['poem-memory/src/memos_backend_capabilities.rs'],
    'memories/activation/vllmkv.py': ['poem-memory/src/memos_vllm_cache.rs', 'poem-cli/src/memos_vllm_runtime.rs'],
    'memories/parametric/lora.py': ['poem-memory/src/memos_backend_capabilities.rs'],
    'memories/textual/tree_text_memory/organize/relation_reason_detector.py': ['poem-memory/src/memos_relation_detector.rs', 'poem-cli/src/memos_structure_runtime.rs'],
    'memories/textual/tree_text_memory/organize/reorganizer.py': ['poem-memory/src/memos_structure.rs', 'poem-cli/src/memos_structure_runtime.rs'],
    'memories/textual/tree_text_memory/organize/manager.py': ['poem-memory/src/memos_mem_organize.rs', 'poem-cli/src/memos_fusion_storage.rs'],
    'memories/textual/tree_text_memory/organize/handler.py': ['poem-memory/src/memos_node_handler.rs'],
    'memories/textual/prefer_text_memory/adder.py': ['poem-memory/src/memos_preference_adder.rs'],
    'memories/textual/prefer_text_memory/extractor.py': ['poem-memory/src/memos_preference_extractor.rs'],
    'memories/textual/prefer_text_memory/retrievers.py': ['poem-memory/src/memos_preference_retriever.rs'],
    'memories/textual/prefer_text_memory/spliter.py': ['poem-memory/src/memos_preference_splitter.rs'],
    'mem_scheduler/webservice_modules/redis_service.py': ['poem-memory/src/memos_backend_capabilities.rs'],
    'mem_scheduler/webservice_modules/rabbitmq_service.py': ['poem-memory/src/memos_backend_capabilities.rs'],
    'mem_scheduler/task_schedule_modules/redis_queue.py': ['poem-memory/src/memos_backend_capabilities.rs'],
    'mem_agent/deepsearch_agent.py': ['poem-memory/src/memos_agent.rs', 'poem-app-server/src/memory_agent_api.rs'],
    'api/handlers/chat_handler.py': ['poem-app-server/src/memory_agent_api.rs', 'poem-app-server/src/http_memory_api.rs'],
    'api/handlers/search_handler.py': ['poem-app-server/src/memory_api.rs', 'poem-memory/src/memos_similarity_filter.rs', 'poem-memory/src/memos_reranker.rs'],
    'api/mcp_serve.py': ['poem-mcp/src/lib.rs'],
    'llms/vllm.py': ['poem-cli/src/memos_vllm_runtime.rs', 'poem-api/src/memos_vllm.rs', 'poem-cli/src/memos_openai_runtime.rs'],
    'llms/openai_new.py': ['poem-memory/src/memos_responses.rs', 'poem-cli/src/memos_openai_runtime.rs'],
    'llms/hf.py': ['poem-cli/src/memos_llm_factory.rs'],
    'llms/hf_singleton.py': ['poem-cli/src/memos_llm_factory.rs'],
    'vec_dbs/qdrant.py': ['poem-api/src/memos_qdrant.rs'],
    'vec_dbs/milvus.py': ['poem-api/src/memos_milvus.rs', 'poem-api/src/memos_milvus_filter.rs'],
}
ALIASES = {
    'sentence': 'sentence_chunker', 'simple': 'chunker', 'charactertext': 'recursive_chunker',
    'markdown': 'chunker', 'simple_tree': 'tree_add', 'naive': '',
    'general': 'cube', 'preference': 'preference_processor', 'simple_preference': 'preference_processor',
    'file_content_parser': 'file_content', 'text_content_parser': 'text_content', 'image_parser': 'image_reader',
    'multi_modal_parser': 'multimodal_dispatch', 'process_preference_memory': 'preference_processor',
    'general_scheduler': 'scheduler', 'optimized_scheduler': 'scheduler_orchestrator',
    'local_queue': 'local_queue', 'orchestrator': 'scheduler_orchestrator', 'dispatcher': 'dispatcher',
    'memory_update_handler': 'memory_update', 'mem_read_handler': 'mem_read',
    'mem_reorganize_handler': 'mem_organize', 'pref_add_handler': 'pref_add_handler',
    'query_handler': 'query_monitor', 'answer_handler': 'working_log', 'add_handler': 'add_handler',
    'monitor_models': 'monitor_model', 'activation_memory_manager': 'activation_manager',
    'memory_filter': 'similarity_filter', 'web_log_ops': 'web_log', 'task_threads': 'scheduler_runtime',
    'openai': 'openai', 'ollama': 'ollama', 'cosine_local': 'reranker', 'noop': 'reranker',
    'llm': 'llm', 'mem_cube': 'cube_config', 'mem_os': 'os_config',
    'mem_reader': 'reader_config', 'graph_db': 'graph_config', 'vec_db': 'vector_config',
    'mem_user': 'user_config', 'mem_scheduler': 'scheduler_config', 'reranker': 'reranker_config',
}


def source(path):
    return path.read_text(encoding='utf-8-sig')


def symbols(tree):
    result = []
    def visit(nodes, prefix=''):
        for node in nodes:
            if isinstance(node, (ast.ClassDef, ast.FunctionDef, ast.AsyncFunctionDef)):
                name = prefix + node.name
                result.append({'name': name, 'line': node.lineno,
                               'kind': 'class' if isinstance(node, ast.ClassDef) else 'function'})
                if isinstance(node, ast.ClassDef):
                    visit(node.body, name + '.')
    visit(tree.body)
    return result


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('--upstream', required=True, type=Path)
    args = parser.parse_args()
    upstream = args.upstream.resolve()
    package = upstream / 'src/memos'
    rust = {p.relative_to(ROOT / 'crates').as_posix(): p for p in (ROOT / 'crates').rglob('*.rs')
            if 'target' not in p.parts}
    index = collections.defaultdict(list)
    for rel, p in rust.items():
        index[p.stem].append(rel)
    entries, routes, factories, config_fields = [], [], [], []
    for p in sorted(package.rglob('*.py')):
        rel = p.relative_to(package).as_posix()
        text = source(p)
        tree, error = None, None
        try:
            tree = ast.parse(text)
        except SyntaxError as exc:
            error = str(exc)
        family = rel.split('/')[0] if '/' in rel else '(root)'
        matches = EXACT.get(rel)
        basis = 'reviewed_component_correspondence' if matches is not None else 'name_candidate'
        if matches is None:
            name = ALIASES.get(p.stem, p.stem)
            matches = index.get('memos_' + name, []) if name else index.get('memos', [])
        if not matches:
            matches = FAMILIES.get(family, [])
            basis = 'family_candidate_only' if matches else 'no_specific_mapping'
        matches = ['crates/' + s for s in matches if s in rust]
        item = {'path': 'src/memos/' + rel, 'family': family,
                'sha256': hashlib.sha256(p.read_bytes()).hexdigest(),
                'lines': len(text.splitlines()), 'symbols': symbols(tree) if tree else [],
                'parse_error': error, 'rust_candidates': matches, 'mapping_basis': basis,
                'behavioral_parity': 'not_established_by_inventory'}
        item['upstream_limit_markers'] = [{'line': i, 'text': line.strip()} for i, line in enumerate(text.splitlines(), 1)
            if re.search(r'NotImplementedError|serves as a placeholder|TODO:', line)]
        entries.append(item)
        if tree:
            for node in ast.walk(tree):
                if isinstance(node, (ast.FunctionDef, ast.AsyncFunctionDef)):
                    for dec in node.decorator_list:
                        if (isinstance(dec, ast.Call) and isinstance(dec.func, ast.Attribute)
                                and dec.func.attr in ('get', 'post', 'put', 'delete', 'patch')
                                and dec.args and isinstance(dec.args[0], ast.Constant)):
                            routes.append({'file': item['path'], 'line': node.lineno,
                                'router': ast.unparse(dec.func.value), 'method': dec.func.attr.upper(),
                                'path': dec.args[0].value, 'handler': node.name,
                                'note': 'declared path; application include_router prefix not resolved'})
                if isinstance(node, (ast.Assign, ast.AnnAssign)):
                    targets = node.targets if isinstance(node, ast.Assign) else [node.target]
                    if any(isinstance(t, ast.Name) and t.id == 'backend_to_class' for t in targets):
                        value = node.value
                        if isinstance(value, ast.Dict):
                            factories.append({'file': item['path'], 'line': node.lineno,
                                'backends': {str(k.value): ast.unparse(v) for k, v in zip(value.keys, value.values)
                                             if isinstance(k, ast.Constant)}})
            if family == 'configs' or rel == 'api/product_models.py':
                for cls in [n for n in tree.body if isinstance(n, ast.ClassDef)]:
                    fields = [{'name': n.target.id, 'line': n.lineno, 'annotation': ast.unparse(n.annotation),
                               'default_expression': ast.unparse(n.value) if n.value else None}
                              for n in cls.body if isinstance(n, ast.AnnAssign) and isinstance(n.target, ast.Name)]
                    config_fields.append({'file': item['path'], 'class': cls.name, 'fields': fields})
    old_path = ROOT / 'docs/memos-migration/source-inventory.json'
    old = {v['module']: v for v in json.loads(source(old_path)).get('modules', [])} if old_path.exists() else {}
    drift = {'added': [v['path'] for v in entries if v['path'] not in old],
             'changed': [v['path'] for v in entries if v['path'] in old and old[v['path']].get('sha256') != v['sha256']],
             'removed': sorted(set(old) - {v['path'] for v in entries})}
    rust_records = []
    selected = [p for rel, p in rust.items() if p.stem.startswith('memos') or
                rel in {s.removeprefix('crates/') for e in entries for s in e['rust_candidates']}]
    for p in sorted(selected):
        text = source(p)
        rust_records.append({'path': p.relative_to(ROOT).as_posix(),
            'sha256': hashlib.sha256(p.read_bytes()).hexdigest(), 'lines': len(text.splitlines()),
            'public_declarations': [{'line': i, 'text': line.strip()} for i, line in enumerate(text.splitlines(), 1)
                if re.search(r'^\s*pub(?:\([^)]*\))?\s+(?:(?:async|const)\s+)?(?:fn|struct|enum|trait|type)\s', line)],
            'public_fields_lexical': [{'line': i, 'text': line.strip()} for i, line in enumerate(text.splitlines(), 1)
                if re.search(r'^\s*pub\s+\w+\s*:', line)],
            'declared_tests': len(re.findall(r'#\[(?:tokio::)?test(?:\(|\])', text)),
            'explicit_limitations': [{'line': i, 'text': line.strip()} for i, line in enumerate(text.splitlines(), 1)
                if re.search(r'unsupported|not yet|not implemented|unbound', line, re.I)]})
    payload = {'date': '2026-10-15', 'upstream_root': str(upstream), 'rust_root': str(ROOT),
               'method': 'AST symbol/config/route/factory inventory + reviewed component candidates; no equivalence inferred',
               'summary': {'python_files': len(entries), 'python_lines': sum(e['lines'] for e in entries),
                   'python_symbols': sum(len(e['symbols']) for e in entries), 'parse_errors': sum(bool(e['parse_error']) for e in entries),
                   'families': dict(collections.Counter(e['family'] for e in entries)),
                   'route_declarations': len(routes), 'rust_files_in_inventory': len(rust_records)},
               'old_inventory_drift': drift, 'python': entries, 'rust': rust_records,
               'routes': routes, 'factories': factories, 'config_classes': config_fields,
               'upstream_tests': [p.relative_to(upstream).as_posix() for p in sorted((upstream/'tests').rglob('test*.py'))]}
    payload['rust_http_route_paths'] = sorted(set(re.findall(r'path:\s*"([^"]+)"', source(ROOT/'crates/poem-app-server/src/http_memory_api.rs'))))
    OUT.mkdir(parents=True, exist_ok=True)
    (OUT/'source-audit.json').write_text(json.dumps(payload, ensure_ascii=False, indent=2), encoding='utf-8')
    md = ['# MemOS-main 逐文件对照索引', '',
          '生成命令：`python scripts/memos-source-audit.py --upstream C:/Users/ljs/Downloads/MemOS-main`', '',
          '**候选映射不是行为等价证明。** reviewed_component_correspondence 表示审阅过组件对应关系；name_candidate 是名称候选；family_candidate_only 仅指同一功能域；no_specific_mapping 表示未建立专门映射。每个文件的方法、行号、哈希和配置字段见 source-audit.json。', '',
          '统计：`' + json.dumps(payload['summary'], ensure_ascii=False) + '`', '']
    for family in sorted(payload['summary']['families']):
        md += ['## ' + family, '', '| Python 源文件 | 行数/符号数 | Rust 对应或候选 | 映射依据 |', '| --- | --- | --- | --- |']
        for e in entries:
            if e['family'] == family:
                md.append('| `' + e['path'] + '` | ' + str(e['lines']) + '/' + str(len(e['symbols'])) + ' | ' +
                          ('<br>'.join('`'+s+'`' for s in e['rust_candidates']) or '未建立专门映射') + ' | ' + e['mapping_basis'] + ' |')
        md.append('')
    md += ['## 上游工厂实际注册表', '']
    for f in factories:
        md += ['- `' + f['file'] + ':' + str(f['line']) + '`：`' + json.dumps(f['backends'], ensure_ascii=False) + '`']
    md += ['', '## 上游路由声明', '', '表内为装饰器声明路径，未合并应用挂载前缀，也不代表每条已经被运行时启用。', '',
           '| 方法 | 声明路径 | Python handler | 文件:行 |', '| --- | --- | --- | --- |']
    for r in routes:
        md.append('| '+r['method']+' | `'+str(r['path'])+'` | `'+r['handler']+'` | `'+r['file']+':'+str(r['line'])+'` |')
    (OUT/'file-matrix.md').write_text('\n'.join(md)+'\n', encoding='utf-8')
    prefixes = {'src/memos/api/routers/server_router.py': '/product',
                'src/memos/api/routers/admin_router.py': '/admin',
                'src/memos/dream/routers/diary_router.py': '/dream/diary',
                'src/memos/dream/routers/trigger_router.py': '/dream/trigger'}
    route_md = ['# HTTP 路由逐项对照', '', '声明存在只证明路由入口；不证明请求、响应、授权或 handler 行为一致。', '',
                '| 上游方法 | 上游完整路径 | Rust 同路径 | 说明 |', '| --- | --- | --- | --- |']
    for r in routes:
        path = prefixes.get(r['file'], '') + str(r['path'])
        exists = path == '/health' or path in payload['rust_http_route_paths']
        route_md.append('| '+r['method']+' | `'+path+'` | '+('有路径声明，需核对方法/行为' if exists else '未发现同路径')+' | `'+r['file']+':'+str(r['line'])+'` |')
    route_md += ['', 'Rust 路径声明：', '', *['- `'+p+'`' for p in payload['rust_http_route_paths']], '',
                 '例如 Rust `/chat/complete` 别名不能代替上游 `/product/chat/complete`；实际请求探测见 synthetic-http-probes.json。']
    (OUT/'route-matrix.md').write_text('\n'.join(route_md)+'\n', encoding='utf-8')
    print(json.dumps({'output': str(OUT), **payload['summary'], 'old_inventory_drift': {k: len(v) for k,v in drift.items()}}, ensure_ascii=False, indent=2))


if __name__ == '__main__':
    main()
