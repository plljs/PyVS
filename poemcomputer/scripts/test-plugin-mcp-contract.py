"""Focused generated MCP schema checks; native execution is tested separately."""
import json
from pathlib import Path

from jsonschema import Draft202012Validator
from referencing import Registry, Resource

root = Path(__file__).resolve().parents[1]
sdk = root / "crates/poem-plugins/sdk"
schema = json.loads((sdk / "host-mcp.schema.json").read_text(encoding="utf-8"))
envelope = json.loads((sdk / "host-call.schema.json").read_text(encoding="utf-8"))
contract = json.loads((sdk / "host-contract.json").read_text(encoding="utf-8"))
Draft202012Validator.check_schema(schema)
registry = Registry().with_resource("host-mcp.schema.json", Resource.from_contents(schema))
call_validator = Draft202012Validator(envelope, registry=registry)
validator = Draft202012Validator(schema)
checks = 0


def expect(value, accepted):
    global checks
    for current in (validator, call_validator):
        actual = current.is_valid(value)
        assert actual == accepted, (value, accepted, list(current.iter_errors(value)))
        checks += 1


expect({"method": "mcp.list"}, True)
expect({"method": "mcp.list", "params": {}}, True)
expect({"method": "mcp.list", "params": {"id": "server"}}, False)
expect({"method": "mcp.list", "params": {"_requestId": "transport-only"}}, False)
for method in ("mcp.connect", "mcp.disconnect", "mcp.reconnect"):
    expected = contract["methodSchemas"][method]
    assert expected["params"] == "host-mcp.schema.json#/$defs/" + method.split(".")[1]
    assert expected["result"] == "host-mcp.schema.json#/$defs/serverList"
    for value in ("server", "  server中\t ", "\ufeff", "x\x00", "x" * 1_000_000):
        expect({"method": method, "params": {"id": value}}, True)
    for value in (None, 3, "", " \t\r\n\u0085\u3000", "x" * 1_000_001):
        expect({"method": method, "params": {"id": value}}, False)
    expect({"method": method}, False)
    expect({"method": method, "params": {}}, False)
    expect({"method": method, "params": {"id": "server", "workspace": "other"}}, False)
    expect({"method": method, "params": {"id": "server", "_requestId": "transport-only"}}, False)
for value in (None, [], "server"):
    expect({"method": "mcp.list", "params": value}, False)

result_validator = Draft202012Validator({"$ref": "#/$defs/serverList", "$defs": schema["$defs"]})
server = dict(id="s", name="s", status="future_runtime_state", type="future_transport",
              source_path=None, detail=None, command=None, url=None, disabled=False,
              tool_count=None, resource_count=None)
assert result_validator.is_valid([server])
assert result_validator.is_valid([{**server, "tool_count": 0, "resource_count": 4,
                                    "source_path": "中/.mcp.json", "detail": "connected",
                                    "command": "fixture", "url": "http://localhost"}])
for name in server:
    missing = dict(server)
    del missing[name]
    assert not result_validator.is_valid([missing]), name
for change in ({"extra": True}, {"disabled": None}, {"tool_count": -1},
               {"resource_count": 1.5}, {"source_path": 1}, {"status": None}):
    assert not result_validator.is_valid([{**server, **change}]), change

# Standard JSON Schema cannot implement the native UTF-8 byte bound. Confirm
# that the extension explicitly records it instead of claiming otherwise.
assert schema["$defs"]["serverId"]["x-poem-maxUtf8Bytes"] == 1_000_000
assert len(("中" * 333_334).encode("utf-8")) > 1_000_000
assert validator.is_valid({"method": "mcp.connect", "params": {"id": "中" * 333_334}})
print(f"PASS: {checks} call/schema assertions; full nullable DTO fields and native-only UTF-8 boundary documented.")
