"""Synthetic loopback probes against the built memos-http-server binary.

No external services or user memories are used. Each child server has a fresh
workspace and a synthetic Bearer token; children are stopped in finally blocks.
"""
import contextlib
import argparse
import http.client
import json
import os
from pathlib import Path
import socket
import subprocess
import tempfile
import time

ROOT = Path(__file__).resolve().parents[1]
OUT = ROOT / 'docs/memos-migration/audit-20261015'
TOKEN = 'synthetic-audit-token'


def request(port, path, body=None):
    conn = http.client.HTTPConnection('127.0.0.1', port, timeout=5)
    try:
        conn.request('GET' if body is None else 'POST', path,
                     None if body is None else json.dumps(body),
                     {'Authorization': 'Bearer ' + TOKEN, 'Content-Type': 'application/json'})
        response = conn.getresponse()
        return {'status': response.status, 'body': json.loads(response.read())}
    finally:
        conn.close()


@contextlib.contextmanager
def server(limit=None):
    with tempfile.TemporaryDirectory(prefix='memos-audit-') as workspace:
        with socket.socket() as sock:
            sock.bind(('127.0.0.1', 0))
            port = sock.getsockname()[1]
        env = os.environ.copy()
        env['MEMOS_AUTH_TOKEN'] = TOKEN
        env['MEMOS_CHAT_LLM_CONFIG'] = 'null'
        env['MEMOS_EMBEDDING_CONFIG'] = 'null'
        env.pop('MEMOS_AUTH_PRINCIPAL', None)
        env.pop('MEMOS_API_KEY', None)
        env.pop('MEMOS_RATE_LIMIT_PER_MINUTE', None)
        if limit is not None:
            env['MEMOS_RATE_LIMIT_PER_MINUTE'] = str(limit)
        proc = subprocess.Popen([str(ROOT/'target/debug/memos-http-server.exe'), workspace,
                                 '127.0.0.1:' + str(port)], env=env,
                                stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
                                creationflags=getattr(subprocess, 'CREATE_NO_WINDOW', 0))
        try:
            for _ in range(100):
                if proc.poll() is not None:
                    raise RuntimeError('probe server exited: ' + str(proc.returncode))
                try:
                    with socket.create_connection(('127.0.0.1', port), timeout=.1):
                        break
                except OSError:
                    time.sleep(.05)
            else:
                raise RuntimeError('probe server readiness timeout')
            yield port
        finally:
            proc.terminate()
            try:
                proc.wait(timeout=5)
            except subprocess.TimeoutExpired:
                proc.kill()
                proc.wait(timeout=5)


def main():
    parser=argparse.ArgumentParser()
    parser.add_argument('--output', type=Path, default=OUT/'repaired-http-probes.json')
    parser.add_argument('--check-repaired', action='store_true')
    args=parser.parse_args()
    result = {}
    with server(1) as port:
        responses = [request(port, '/health') for _ in range(3)]
        result['rate_limit_one_new_connection_per_request'] = responses
    with server() as port:
        a = {'workspaceId': 'audit-workspace', 'userId': 'audit-user',
             'sessionId': 'audit-session', 'cubeId': 'cube-a'}
        b = dict(a, cubeId='cube-b')
        result['create_cubes'] = [request(port, '/product/create_cube', {'identity': i, 'name': i['cubeId']}) for i in (a, b)]
        add = request(port, '/product/add', {'identity': a, 'key': 'only-a', 'value': 'synthetic_orchid_marker'})
        result['add_cube_a'] = add
        result['search_cube_b'] = request(port, '/product/search', {'identity': b, 'query': 'synthetic_orchid_marker', 'limit': 5})
        result['agent_cube_b'] = request(port, '/product/agent', {'identity': b, 'query': 'synthetic_orchid_marker', 'limit': 5})
        result['export_cube_b'] = request(port, '/product/export', {'identity': b})
        result['upstream_search_top_k'] = request(port, '/product/search', {'user_id': 'audit-user', 'workspace_id': 'audit-workspace', 'session_id': 'audit-session', 'mem_cube_id': 'cube-a', 'query': 'synthetic_orchid_marker', 'top_k': 5})
        result['upstream_chat_query'] = request(port, '/chat/complete', {'user_id': 'audit-user', 'query': 'hello'})
        result['product_chat_complete_route'] = request(port, '/product/chat/complete', {'user_id': 'audit-user', 'query': 'hello'})
    OUT.mkdir(parents=True, exist_ok=True)
    args.output.write_text(json.dumps(result, ensure_ascii=False, indent=2), encoding='utf-8')
    if args.check_repaired:
        assert [r['status'] for r in result['rate_limit_one_new_connection_per_request']]==[200,429,429]
        assert result['agent_cube_b']['body']['context']==[]
        assert result['export_cube_b']['body']['entries']==[]
        assert result['upstream_search_top_k']['status']==200
        assert result['upstream_chat_query']['status']==503
        assert result['product_chat_complete_route']['status']==503
    print(json.dumps(result, ensure_ascii=False, indent=2))


if __name__ == '__main__':
    main()
