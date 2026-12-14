"""Public command envelopes, including refs reached through host-call."""
import json
from pathlib import Path
from jsonschema import Draft202012Validator
from referencing import Registry, Resource

sdk = Path(__file__).resolve().parent.parent / 'crates/poem-plugins/sdk'
documents = {p.name: json.loads(p.read_text(encoding='utf-8')) for p in sdk.glob('host-*.schema.json')}
registry = Registry().with_resources((name, Resource.from_contents(doc)) for name, doc in documents.items())
schema = documents['host-commands.schema.json']
Draft202012Validator.check_schema(schema)
validators = [Draft202012Validator(schema, registry=registry), Draft202012Validator(documents['host-call.schema.json'], registry=registry)]
for validator in validators:validator.validate({'method':'commands.list'})
revision = '01234567-89ab-4def-8123-456789abcdef'

def check(method, params, expected=True):
    for validator in validators:
        assert validator.is_valid({'method': 'commands.' + method, 'params': params}) == expected, (method, params)

check('register', {'name': 'office', 'content': 'Office: $ARGUMENTS'})
check('register', {'name': 'office:slides', 'content': 'Run', 'description': 'Slides', 'activateMcp': ['office-host'], 'expectedRevision': revision})
check('list', {})
check('remove', {'name': 'office', 'expectedRevision': revision})
for name in ['', '/office', ':office', 'office:', 'office::slides', 'office\n', 'x'*65]:
    check('register', {'name': name, 'content': 'Run'}, False)
for params in [
    {'name': 'office', 'content': 'Run', 'callback': 'execute'},
    {'name': 'office', 'content': ''},
    {'name': 'office', 'content': 'x'*65537},
    {'name': 'office', 'content': 'Run', 'expectedRevision': 'initial'},
    {'name': 'office', 'content': 'Run', 'activateMcp': ['other:host']},
    {'name': 'office', 'content': 'Run', 'activateMcp': ['host', 'host']},
]:
    check('register', params, False)
check('list', {'pluginId': 'other'}, False)
check('remove', {'name': 'office'}, False)
entry = {'definition': {'name': 'office', 'content': 'Run', 'description': '', 'activateMcp': []}, 'revision': revision}
for name, value in [('register', entry), ('list', [entry]), ('remove', None)]:
    Draft202012Validator({'$defs': schema['$defs'], '$ref': '#/$defs/' + name + 'Result'}).validate(value)
print('PASS: command create/CAS/list/remove parameters and results, closed fields, bounds and host-call refs; native byte/trim/casefold/CAS checks remain authoritative.')
