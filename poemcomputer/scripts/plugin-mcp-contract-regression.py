"""Structural MCP contract checks; not authorization or real WebView evidence."""
from pathlib import Path
import json
from jsonschema import Draft202012Validator

sdk = Path(__file__).resolve().parent.parent / "crates/poem-plugins/sdk"
schema = json.loads((sdk / "host-mcp.schema.json").read_text(encoding="utf-8"))
contract = json.loads((sdk / "host-contract.json").read_text(encoding="utf-8"))
Draft202012Validator.check_schema(schema)
request = Draft202012Validator(schema)
results = Draft202012Validator({"$defs": schema["$defs"], "$ref": "#/$defs/serverList"})

request.validate({"method": "mcp.list"})
request.validate({"method": "mcp.list", "params": {}})
for method in ("connect", "disconnect", "reconnect"):
    name = "mcp." + method
    request.validate({"method": name, "params": {"id": "  server:中\t  "}})
    for params in ({}, {"id": None}, {"id": 1}, {"id": ""},
                   {"id": " \t\n\u0085\u3000"}, {"id": "server", "workspace": "other"}):
        assert not request.is_valid({"method": name, "params": params}), (name, params)
    assert not request.is_valid({"method": name}), name
    assert contract["methodSchemas"][name]["result"].endswith("#/$defs/serverList")
assert not request.is_valid({"method": "mcp.list", "params": {"id": "server"}})
assert not request.is_valid({"method": "mcp.authenticate", "params": {"id": "server"}})

# Representative wire values follow the native GuiMcpServer DTO, including
# explicit nulls and forward-compatible diagnostic states. Native field drift
# is independently checked by generate-plugin-sdk-contract.cjs.
server = dict(id="server", name="Server", status="vendor-future-state", type="http",
              source_path=None, detail=None, command=None, url=None,
              disabled=False, tool_count=0, resource_count=None)
results.validate([])
results.validate([server])
for invalid in (dict(server, url="https://user:secret@example.test"), dict(server, command="node --token=secret"), dict(server, detail="stderr secret"), dict(server, disabled="false"), dict(server, tool_count=-1),
                dict(server, resource_count=1.5), dict(server, unknown=True)):
    assert not results.is_valid([invalid]), invalid
missing = dict(server)
del missing["detail"]
assert not results.is_valid([missing])
for method in ("resources.list", "resources.templates", "prompts.list"):
    request.validate({"method": "mcp." + method, "params": {"id": "server"}})
    assert not request.is_valid({"method": "mcp." + method, "params": {"id": "server", "unknown": True}})
request.validate({"method": "mcp.resources.read", "params": {"id": "server", "uri": "file:///report"}})
assert not request.is_valid({"method": "mcp.resources.read", "params": {"id": "server"}})
request.validate({"method": "mcp.prompts.get", "params": {"id": "server", "name": "review", "arguments": {"topic": ""}}})
for args in (None, [], {"topic": 1}, {str(i): "" for i in range(129)}):
    assert not request.is_valid({"method": "mcp.prompts.get", "params": {"id": "server", "name": "review", "arguments": args}})

prompt = Draft202012Validator({"$defs": schema["$defs"], "$ref": "#/$defs/promptsGetResult"})
for definition, row in (
    ("resourcesListResult", {"uri": "file:///report", "name": "Report", "mimeType": None, "description": None}),
    ("resourceTemplatesResult", {"uriTemplate": "file:///{name}", "name": "Report", "mimeType": None, "description": ""}),
    ("resourcesReadResult", {"uri": "file:///report", "mimeType": None, "text": "", "blob": None}),
    ("promptsListResult", {"name": "review", "description": "", "arguments": [{"name": "topic", "description": "", "required": False}]}),
):
    value = Draft202012Validator({"$defs": schema["$defs"], "$ref": "#/$defs/" + definition})
    value.validate([])
    value.validate([row])
    assert not value.is_valid([dict(row, unknown=True)])
blocks = [{"type": "text", "text": ""}, {"type": "image", "data": "", "mimeType": "image/png"},
          {"type": "audio", "data": "", "mimeType": "audio/wav"},
          {"type": "resource_link", "uri": "file:///report", "name": "Report"},
          {"type": "resource", "resource": {"uri": "file:///report", "blob": ""}},
          {"type": "resource", "uri": "file:///report", "text": ""},
          {"type": "vendor-extension", "data": {"future": True}}]
for block in blocks:
    prompt.validate({"messages": [{"role": "assistant", "content": block}], "_meta": {"vendor": True}})
for block in ({"type": "text"}, {"type": "audio", "data": 1, "mimeType": "audio/wav"},
              {"type": "resource", "resource": {"uri": "file:///report"}}, {"type": "x", "_meta": None}):
    assert not prompt.is_valid({"messages": [{"role": "user", "content": block}]})
assert not prompt.is_valid({"messages": [], "description": None})
assert not prompt.is_valid({"messages": [{"role": "system", "content": {"type": "text", "text": "x"}}]})
print("PASS: nine MCP request/result contracts, bounded prompt arguments, multimodal/extensions and nullable resource fields; UTF-8 byte bounds remain native-authoritative.")
