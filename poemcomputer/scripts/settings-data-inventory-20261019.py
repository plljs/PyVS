"""Read-only settings/session inventory. Never prints keys, tokens or chat content."""
import collections
import json
import os
from pathlib import Path

home = Path.home()
gui = Path(os.environ.get('APPDATA', str(home))) / 'poem-gui' / 'sessions'
roots = []
for file in (home / '.poem/cache/session-roots').glob('*.json'):
    try:
        value = json.loads(file.read_text(encoding='utf-8-sig'))
        if isinstance(value, str):
            roots.append(Path(value))
    except (OSError, ValueError):
        pass
registered = list(roots)
try:
    roots.extend(Path(value) for value in json.loads((gui / 'session-roots.json').read_text(encoding='utf-8-sig')) if isinstance(value, str))
except (OSError, ValueError):
    pass

counts = collections.Counter()
ids = collections.Counter()
for root in registered:
    if not root.is_dir():
        counts['missing_roots'] += 1
        continue
    counts['existing_roots'] += 1
    try:
        for directory in root.iterdir():
            if directory.is_dir() and (directory / 'transcript.poemai.txt').is_file():
                counts['canonical_files'] += 1
                ids[directory.name] += 1
                if not (directory / 'metadata.json').is_file():
                    counts['canonical_without_metadata_file'] += 1
    except OSError:
        counts['unreadable_roots'] += 1

legacy = []
for file in gui.glob('*.json'):
    if file.name == 'session-roots.json':
        continue
    try:
        data = json.loads(file.read_text(encoding='utf-8-sig'))
        if isinstance(data, dict) and isinstance(data.get('messages'), list) and isinstance(data.get('id'), str):
            copies = {str(root / data['id'] / 'transcript.poemai.txt') for root in roots if (root / data['id'] / 'transcript.poemai.txt').is_file()}
            legacy.append({'file': file.name, 'messages': len(data['messages']), 'canonical_copies_in_discovered_roots': len(copies)})
    except (OSError, ValueError):
        pass

settings = []
for file in [home / '.poem/settings.json', home / '.poemai/settings.json']:
    try:
        data = json.loads(file.read_text(encoding='utf-8-sig'))
        working_directory = data.get('gui', {}).get('working_directory')
        permissions = data.get('permissions', {})
        settings.append({'path': str(file), 'memory_mode': data.get('memoryMode'), 'working_directory': working_directory,
                         'permission_counts': {key: len(value) for key, value in permissions.items() if key in ('allow', 'ask', 'deny') and isinstance(value, list)},
                         'memory_vector_configured': isinstance(data.get('memoryVector'), dict),
                         'memory_embedding_configured': isinstance(data.get('memoryEmbedding'), dict)})
    except (OSError, ValueError):
        pass

print(json.dumps({'read_only': True, 'settings': settings, 'registered_roots': len(registered), **counts,
                  'distinct_session_ids_in_registered_roots': len(ids), 'duplicated_session_ids': sum(value > 1 for value in ids.values()),
                  'legacy_gui_path': str(gui), 'legacy_gui_flat_json_files': len(list(gui.glob('*.json'))),
                  'legacy_chat_files': legacy, 'legacy_chat_messages': sum(row['messages'] for row in legacy)}, ensure_ascii=False, indent=2))
