"""Exercise a staged CLI against a local Anthropic SSE fixture; no external service."""
from pathlib import Path
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import copy
import os
import subprocess
import sys
import tempfile
import threading
import zipfile

repo = Path(__file__).resolve().parent.parent
app = Path(sys.argv[1]).resolve(strict=True)
cli = app / 'poemcli.exe'
root = Path(tempfile.mkdtemp(prefix='plugin-command-runtime-', dir=repo / 'artifacts'))
print(str(root), flush=True)
for folder in ('workspace', 'profile', 'home', 'temp', 'source', 'logs'):
    (root / folder).mkdir()
requests = []


class Handler(BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers['Content-Length'])))
        requests.append(body)
        (root / 'requests.json').write_text(json.dumps(requests, indent=2), encoding='utf-8')
        events = [
            ('message_start', {'type': 'message_start', 'message': {'id': 'local-command', 'type': 'message', 'role': 'assistant', 'content': [], 'model': 'command-fixture', 'stop_reason': None, 'usage': {'input_tokens': 10, 'output_tokens': 1}}}),
            ('content_block_start', {'type': 'content_block_start', 'index': 0, 'content_block': {'type': 'text', 'text': ''}}),
            ('content_block_delta', {'type': 'content_block_delta', 'index': 0, 'delta': {'type': 'text_delta', 'text': 'local command completed'}}),
            ('content_block_stop', {'type': 'content_block_stop', 'index': 0}),
            ('message_delta', {'type': 'message_delta', 'delta': {'stop_reason': 'end_turn'}, 'usage': {'output_tokens': 3}}),
            ('message_stop', {'type': 'message_stop'}),
        ]
        response = ''.join(f'event: {event}\ndata: {json.dumps(value)}\n\n' for event, value in events).encode()
        self.send_response(200)
        self.send_header('Content-Type', 'text/event-stream')
        self.send_header('Content-Length', str(len(response)))
        self.end_headers()
        self.wfile.write(response)


server = ThreadingHTTPServer(('127.0.0.1', 0), Handler)
thread = threading.Thread(target=server.serve_forever, daemon=True)
thread.start()
env = os.environ.copy()
env.update(POEM_CONFIG_DIR=str(root / 'profile'), POEM_CODE_PLUGIN_CACHE_DIR=str(root / 'plugins'),
           HOME=str(root / 'home'), USERPROFILE=str(root / 'home'),
           APPDATA=str(root / 'home/AppData/Roaming'), LOCALAPPDATA=str(root / 'home/AppData/Local'),
           TEMP=str(root / 'temp'), TMP=str(root / 'temp'),
           POEMAI_API_KEY='local-fixture-key', POEMAI_MODEL='command-fixture', POEMAI_PROVIDER='anthropic',
           POEMAI_TIMEOUT='15000', POEM_CODE_DISABLE_AUTO_MEMORY='1',
           POEM_CODE_MANAGED_SETTINGS_PATH=str(root / 'managed-settings'),
           POEMAI_BASE_URL=f'http://127.0.0.1:{server.server_port}/v1/messages')
for key in ('POEM_PLUGIN_MARKETPLACE_URL', 'POEM_PLUGIN_TX_ROOT', 'POEM_PLUGIN_TX_STOP', 'POEM_GROUP_CRASH_ROOT', 'POEM_GROUP_CRASH_PHASE'):
    env.pop(key, None)
for key in ('HTTP_PROXY', 'HTTPS_PROXY', 'ALL_PROXY', 'http_proxy', 'https_proxy', 'all_proxy', 'POEMAI_PROXY', 'POEM_CODE_SIMPLE'):
    env.pop(key, None)
(root / 'profile/settings.json').write_text(json.dumps({'language': 'en', 'sandbox': {'enabled': False, 'failIfUnavailable': False, 'allowUnsandboxedCommands': True}}), encoding='utf-8')
manifest = {'$schema': 'https://agent-plugins.org/schemas/1.0.0/plugin.schema.json',
            'name': 'office-command-fixture', 'version': '1.0.0', 'extensions': {'com.poem': {
    'apiVersion': '1', 'runtime': {'kind': 'declarative'},
    'commands': {'office': {'content': '---\ndisable-model-invocation: true\n---\nOFFICE_NATIVE_EXPANSION: $ARGUMENTS', 'description': 'Local office fixture'}}}}}
(root / 'source/plugin.json').write_text(json.dumps(manifest), encoding='utf-8-sig')
commands = []


def run(*args, fail=False):
    result = subprocess.run([str(cli), *map(str, args)], cwd=root / 'workspace', env=env,
                            capture_output=True, text=True, encoding='utf-8', errors='replace', timeout=90)
    record = {'args': list(map(str, args)), 'exit': result.returncode, 'stdout': result.stdout, 'stderr': result.stderr}
    commands.append(record)
    (root / 'commands.json').write_text(json.dumps(commands, indent=2), encoding='utf-8')
    assert (result.returncode != 0) if fail else (result.returncode == 0), record
    return result


try:
    pvix = root / 'office.pvix'
    run('plugin', 'package', root / 'source', pvix)
    with zipfile.ZipFile(pvix) as package:
        portable_header = json.loads(package.read('pvix.json').decode('utf-8-sig'))
    admission_checks = []
    legacy_embedded_limit_observed = False
    for case, expected in [
        ('missing-schema', 'missing $schema'), ('invalid-name', 'Invalid plugin command name'),
        ('duplicate-name', 'Duplicate plugin command name'), ('file-collision', 'Duplicate plugin command name'),
        ('manifest-size', 'exceeds 8 MiB'), ('source-size', 'exceeds 1 MiB'), ('command-count', 'count exceeds 256'),
        ('activation-scope', 'activateMcp'), ('activation-duplicate', 'activateMcp'), ('activation-count', 'activateMcp'),
    ]:
        payload = copy.deepcopy(manifest)
        identity = 'command-bad-' + case
        payload['name'] = identity
        declarations = payload['extensions']['com.poem']['commands']
        extra = {}
        if case == 'missing-schema':
            del payload['$schema']
        elif case == 'invalid-name':
            declarations['bad name'] = declarations.pop('office')
        elif case == 'duplicate-name':
            declarations['Office'] = {'content': 'Duplicate'}
        elif case == 'file-collision':
            extra['commands/office.md'] = 'Duplicate file command'
        elif case == 'manifest-size':
            payload['description'] = 'x' * (8 * 1024 * 1024)
        elif case == 'source-size':
            extra['commands/large.md'] = 'x' * (1024 * 1024 + 1)
        elif case == 'command-count':
            payload['extensions']['com.poem']['commands'] = {f'c{i}': {'content': 'Command'} for i in range(257)}
        elif case == 'activation-scope':
            declarations['office']['activateMcp'] = ['another-plugin:host']
        elif case == 'activation-duplicate':
            declarations['office']['activateMcp'] = ['host', 'HOST']
        elif case == 'activation-count':
            declarations['office']['activateMcp'] = [f'host{i}' for i in range(17)]
        header = copy.deepcopy(portable_header)
        for key in ('id', 'name', 'display_name'):
            header[key] = identity
        archive = root / (identity + '.pvix')
        with zipfile.ZipFile(archive, 'w', compression=zipfile.ZIP_STORED) as package:
            package.writestr('pvix.json', json.dumps(header))
            package.writestr('plugin.json', json.dumps(payload))
            for name, text in extra.items():
                package.writestr(name, text)
        rejected = run('plugin', 'install', archive, fail=True)
        rejection = rejected.stdout + rejected.stderr
        if case == 'manifest-size' and 'embedded plugin manifest is too large' in rejection:
            legacy_embedded_limit_observed = True
        else:
            assert expected in rejection, f'{case}: unexpected rejection; see commands.json'
        assert not (root / 'plugins' / identity).exists(), f'{case}: rejected plugin was published'
        admission_checks.append(case)
    run('plugin', 'install', pvix)
    run('query', '/OFFICE slides')
    assert len(requests) == 1, 'Unexpected request count; see requests.json'
    assert 'OFFICE_NATIVE_EXPANSION: slides' in json.dumps(requests[0]), 'Missing expansion; see requests.json'
    run('query', '/office-command-fixture:office report')
    assert len(requests) == 2, 'Unexpected request count; see requests.json'
    assert 'OFFICE_NATIVE_EXPANSION: report' in json.dumps(requests[1]), 'Missing canonical expansion; see requests.json'
    run('plugin', 'disable', 'office-command-fixture')
    run('query', '/office-command-fixture:office denied', fail=True)
    assert len(requests) == 2, 'Disabled command contacted the model'

    large_source = root / 'large-source'
    large_source.mkdir()
    large = copy.deepcopy(manifest)
    large['name'] = 'large-manifest-fixture'
    large['manifestBudgetPadding'] = 'x' * (2 * 1024 * 1024)
    (large_source / 'plugin.json').write_text(json.dumps(large), encoding='utf-8-sig')
    large_pvix = root / 'large.pvix'
    run('plugin', 'package', large_source, large_pvix)
    run('plugin', 'install', large_pvix)
    run('plugin', 'remove', 'large-manifest-fixture')

    process_source = root / 'process-source'
    process_source.mkdir()
    marker = root / 'process-starts.txt'
    process_manifest = {'$schema': manifest['$schema'], 'name': 'office-launcher', 'version': '1.0.0',
                        'extensions': {'com.poem': {
        'runtime': {'kind': 'python', 'protocol': 'mcp', 'entry': 'server.py', 'args': [str(marker)]},
        'commands': {
            'launch': {'content': 'PROCESS_COMMAND_EXPANSION: $ARGUMENTS', 'activateMcp': ['office-launcher-host']},
            'broken': {'content': 'Never expand', 'activateMcp': ['office-launcher-host', 'missing']}
        }}}}
    (process_source / 'plugin.json').write_text(json.dumps(process_manifest), encoding='utf-8')
    (process_source / 'server.py').write_text('''import json,sys
with open(sys.argv[1], 'a') as f: f.write('start\\n')
for line in sys.stdin:
    request = json.loads(line)
    if 'id' not in request: continue
    method = request['method']
    result = {'protocolVersion':'2024-11-05','capabilities':{'tools':{}},'serverInfo':{'name':'command-process','version':'1'}} if method == 'initialize' else {'tools':[]} if method == 'tools/list' else {}
    print(json.dumps({'jsonrpc':'2.0','id':request['id'],'result':result}), flush=True)
''', encoding='utf-8')
    process_pvix = root / 'process.pvix'
    run('plugin', 'package', process_source, process_pvix)
    run('plugin', 'install', process_pvix)
    run('plugin', 'doctor', 'office-launcher')
    assert not marker.exists(), 'Installing/inspecting an ordinary process plugin started its host'
    run('query', '/office-launcher:broken', fail=True)
    assert not marker.exists(), 'An invalid activation plan partially started a host'
    assert len(requests) == 2, 'Invalid activation contacted the model'
    run('query', '/launch slides')
    assert marker.read_text().splitlines() == ['start'], 'Explicit command did not start exactly one host'
    assert len(requests) == 3 and 'PROCESS_COMMAND_EXPANSION: slides' in json.dumps(requests[2])
    run('plugin', 'disable', 'office-launcher')
    run('query', '/office-launcher:launch denied', fail=True)
    assert len(requests) == 3 and marker.read_text().splitlines() == ['start'], 'Disabled command restarted a host or contacted the model'
    run('plugin', 'remove', 'office-launcher')
    summary = {'passed': True, 'candidate': str(app), 'evidence': str(root), 'commands': len(commands),
               'localProviderRequests': len(requests), 'actualNonInteractiveCli': True,
               'rejectedPvixAdmissionCases': admission_checks, 'utf8BomManifest': True,
               'legacyEmbeddedManifestLimitObserved': legacy_embedded_limit_observed,
               'twoMiBEmbeddedManifestPackageAndInstall': True,
               'actualProcessCommandActivation': True, 'invalidActivationPlanDidNotStartHost': True,
               'actualExternalService': False, 'actualWebViewVerified': False}
    (root / 'result.json').write_text(json.dumps(summary, indent=2), encoding='utf-8')
    print(json.dumps(summary))
except Exception as error:
    (root / 'result.json').write_text(json.dumps({'passed': False, 'candidate': str(app), 'evidence': str(root),
                                                'error': str(error), 'commands': len(commands),
                                                'localProviderRequests': len(requests)}, indent=2), encoding='utf-8')
    raise
finally:
    server.shutdown()
    server.server_close()
    thread.join(timeout=5)
