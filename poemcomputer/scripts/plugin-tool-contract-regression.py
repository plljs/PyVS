"""Tool envelope checks; dynamic tool schemas and authorization remain native."""
import json
from pathlib import Path
from jsonschema import Draft202012Validator

sdk = Path(__file__).resolve().parent.parent / "crates/poem-plugins/sdk"
schema = json.loads((sdk / "host-tools.schema.json").read_text(encoding="utf-8"))
Draft202012Validator.check_schema(schema)
request = Draft202012Validator(schema)
for method in ("tools.list", "tools.describe"):
    request.validate({"method": method})
    request.validate({"method": method, "params": {}})
    assert not request.is_valid({"method": method, "params": {"sessionId": "other"}})
for params in ({"sessionId": "session", "name": "Read"},
               {"sessionId": "session", "name": "Custom", "input": {"anything": [1, True]}}):
    request.validate({"method": "tools.call", "params": params})
for params in ({}, {"sessionId": "session", "name": " "},
               {"sessionId": "session", "name": "Read", "input": None},
               {"sessionId": "session", "name": "Read", "unknown": True}):
    assert not request.is_valid({"method": "tools.call", "params": params})

def result(name):
    return Draft202012Validator({"$defs": schema["$defs"], "$ref": "#/$defs/" + name + "Result"})

listing = result("list")
listing.validate([{"name": "Custom", "description": "", "input_schema": {"type": "object"}, "output_schema": True}])
assert not listing.is_valid([{"name": "Custom", "description": ""}])
result("describe").validate({"complete": True, "discoveryState": "connected_catalog", "servers": [], "listMethod": "tools.list", "discoverMethod": "mcp.connect"})
execution = dict(content="done", isError=False, toolUseId="tool", requiresContextApplication=False,
                 contextEffects=dict(applied=False, modelMessages=[], allowedTools=[], model=None, effort=None))
for value in (None, True, 42, "text", [1, "two"], {"nested": True}):
    result("call").validate(dict(execution, structuredOutput=value))
invalid = dict(execution, structuredOutput=None)
invalid["contextEffects"] = dict(execution["contextEffects"], applied=True)
assert not result("call").is_valid(invalid)
print("PASS: three tool envelopes, arbitrary JSON structured output and unapplied context effects; no dynamic tool-schema or permission completeness claim.")
