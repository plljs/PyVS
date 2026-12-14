"""Exercise the real Poem CLI message-board stdio entry with isolated storage.

Usage: python scripts/agent-board-mcp-regression.py PATH_TO_POEM_CLI_APP
Uses only the Python standard library. No model, network, installed config or
test-binary startup constructors participate in this protocol regression.
"""

import json
import os
from pathlib import Path
import queue
import subprocess
import sys
import tempfile
import threading


class Server:
    def __init__(self, executable, workspace, config, session):
        env = os.environ.copy()
        env.update(
            POEM_CONFIG_DIR=str(config), CLAUDE_CONFIG_DIR=str(config),
            HOME=str(workspace.parent), USERPROFILE=str(workspace.parent),
            APPDATA=str(workspace.parent), LOCALAPPDATA=str(workspace.parent),
            POEM_CODE_USE_COWORK_PLUGINS="0", USER_TYPE="test",
        )
        self.process = subprocess.Popen(
            [str(executable), "--mcp-server", "--agent-board-session", session],
            cwd=workspace, env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
            stderr=subprocess.PIPE, text=True, encoding="utf-8", bufsize=1,
        )
        self.responses = queue.Queue()
        self.diagnostics = []

        def stdout():
            try:
                for line in self.process.stdout:
                    # Any nonprotocol text is a regression, including log lines.
                    self.responses.put(json.loads(line))
            except Exception as error:
                self.responses.put(error)
            finally:
                self.responses.put(EOFError("MCP process closed stdout"))

        def stderr():
            for line in self.process.stderr:
                self.diagnostics.append(line.rstrip())
                del self.diagnostics[:-40]

        self.readers = [threading.Thread(target=stdout, daemon=True),
                        threading.Thread(target=stderr, daemon=True)]
        for reader in self.readers:
            reader.start()

    def send(self, frame):
        self.process.stdin.write(json.dumps(frame, ensure_ascii=False) + "\n")
        self.process.stdin.flush()

    def request(self, request_id, method, params=None):
        frame = {"jsonrpc": "2.0", "id": request_id, "method": method}
        if params is not None:
            frame["params"] = params
        self.send(frame)
        try:
            response = self.responses.get(timeout=20)
        except queue.Empty as error:
            raise AssertionError(f"MCP response timeout: {self.diagnostics}") from error
        if isinstance(response, Exception):
            raise AssertionError(f"Invalid protocol stdout: {response}; {self.diagnostics}")
        assert response["jsonrpc"] == "2.0", response
        assert type(response["id"]) is type(request_id), response
        assert response["id"] == request_id, response
        return response

    def initialize(self):
        init = self.request("initialize", "initialize", {"protocolVersion": "2025-06-18"})
        assert init["result"]["serverInfo"]["name"] == "Poem Agent Board", init
        assert init["result"]["capabilities"] == {"tools": {}}, init
        self.send({"jsonrpc": "2.0", "method": "notifications/initialized"})

    def tool(self, request_id, name, arguments, success=True, meta=None):
        params = {"name": name, "arguments": arguments}
        if meta is not None:
            params["_meta"] = meta
        response = self.request(request_id, "tools/call", params)
        assert "error" not in response, response
        result = response["result"]
        assert result["isError"] is (not success), result
        if success:
            assert json.loads(result["content"][0]["text"]) == result["structuredContent"]
            return result["structuredContent"]
        return result

    def close(self):
        self.process.stdin.close()
        try:
            self.process.wait(timeout=5)
        except subprocess.TimeoutExpired:
            self.process.kill()
            self.process.wait(timeout=5)
            raise AssertionError("MCP process did not close after stdin EOF")
        finally:
            for reader in self.readers:
                reader.join(timeout=5)
        assert self.process.returncode == 0, self.diagnostics

    def __enter__(self):
        return self

    def __exit__(self, error_type, error, traceback):
        if error_type is None:
            self.close()
        else:
            if self.process.poll() is None:
                self.process.kill()
            self.process.wait(timeout=5)
            for reader in self.readers:
                reader.join(timeout=5)


def run(executable):
    with tempfile.TemporaryDirectory(prefix="poem-board-mcp-") as tmp:
        root = Path(tmp)
        workspace, config = root / "workspace", root / "config"
        workspace.mkdir()
        config.mkdir()
        settings = config / "settings.json"
        allow = {"permissions": {"allow": ["CreateAgentChannel", "PostAgentChannel"]}}
        settings.write_text(json.dumps(allow), encoding="utf-8")
        with Server(executable, workspace, config, "main-board") as server:
            assert server.request(0, "tools/list")["error"]["code"] == -32002
            server.initialize()
            catalog = server.request(1, "tools/list")["result"]["tools"]
            assert {tool["name"] for tool in catalog} == {
                "ListAgentChannels", "CreateAgentChannel", "UpsertAgentChannel",
                "SubscribeAgentChannel", "UnsubscribeAgentChannel",
                "SetAgentChannelSubscriptions", "PostAgentChannel", "ReadAgentChannel",
            }, catalog
            assert server.request(2, "tools/list", {"cursor": "bad"})["error"]["code"] == -32602
            assert server.request(3, "tools/call", {"name": "Bash", "arguments": {}})["error"]["code"] == -32602
            assert server.request(4, "tools/call", {"name": "ListAgentChannels", "arguments": {"caller": "fake"}})["error"]["code"] == -32602
            channel = server.tool(5, "CreateAgentChannel", {"name": "report"})["channel_id"]
            post = {"channel_id": channel, "message": "主 Agent report 🌱", "notify": False}
            first = server.tool(6, "PostAgentChannel", post, meta={"caller": "fake", "session_id": "escape"})
            assert server.tool(6, "PostAgentChannel", post) == first
            server.tool(6, "PostAgentChannel", dict(post, message="changed"), success=False)
            assert server.tool("6", "PostAgentChannel", post)["post_id"] != first["post_id"]
            settings.write_text(json.dumps({"permissions": {"allow": ["PostAgentChannel"], "deny": ["PostAgentChannel"]}}), encoding="utf-8")
            server.tool(7, "PostAgentChannel", post, success=False)
            settings.write_text(json.dumps({"permissions": {"allow": ["PostAgentChannel"], "ask": ["PostAgentChannel"]}}), encoding="utf-8")
            server.tool(8, "PostAgentChannel", post, success=False)
            settings.write_text(json.dumps(allow), encoding="utf-8")
            server.tool(9, "PostAgentChannel", post)
            history = server.tool(10, "ReadAgentChannel", {"channel_id": channel})
            assert history["total_posts"] == 3, history
            assert all(post["sender"] == "main" for post in history["messages"]), history
            settings.write_text("{invalid settings", encoding="utf-8")
            server.tool(11, "PostAgentChannel", post, success=False)
            settings.write_text(json.dumps(allow), encoding="utf-8")
            assert server.tool(12, "ReadAgentChannel", {"channel_id": channel})["total_posts"] == 3
        with Server(executable, workspace, config, "main-board") as server:
            server.initialize()
            assert server.tool(1, "ReadAgentChannel", {"channel_id": channel})["total_posts"] == 3
            new = server.tool(6, "PostAgentChannel", post)
            assert new["post_id"] != first["post_id"], "new connection has independent request identity"
            assert server.tool(2, "ReadAgentChannel", {"channel_id": channel})["total_posts"] == 4
        with Server(executable, workspace, config, "another-board") as server:
            server.initialize()
            assert server.tool(1, "ListAgentChannels", {})["count"] == 0
            server.tool(2, "ReadAgentChannel", {"channel_id": channel}, success=False)
        # The compatibility entry still advertises an empty native catalog.
        frames = [
            {"jsonrpc": "2.0", "id": 0, "method": "initialize"},
            {"jsonrpc": "2.0", "method": "notifications/initialized"},
            {"jsonrpc": "2.0", "id": 1, "method": "tools/list"},
        ]
        env = os.environ.copy()
        env.update(POEM_CONFIG_DIR=str(config), CLAUDE_CONFIG_DIR=str(config), HOME=str(root), USERPROFILE=str(root))
        result = subprocess.run([str(executable), "--mcp-server"], cwd=workspace, env=env,
            input="\n".join(map(json.dumps, frames))+"\n", capture_output=True, text=True, encoding="utf-8", timeout=20)
        assert result.returncode == 0, result.stderr
        rows = [json.loads(line) for line in result.stdout.splitlines()]
        assert rows[-1]["result"]["tools"] == [], rows
        for session in ["../escape", "C:\\escape", "x/y", "", "."]:
            result = subprocess.run([str(executable), "--mcp-server", "--agent-board-session", session],
                cwd=workspace, env=env, input="", capture_output=True, text=True, encoding="utf-8", timeout=20)
            assert result.returncode != 0 and result.stdout == "", (session, result)
    print("PASS: real CLI stdio lifecycle, native board storage, permissions/revocation, idempotency, Unicode, reconnect/restart, session isolation and compatibility")


if __name__ == "__main__":
    if len(sys.argv) != 2:
        raise SystemExit(__doc__)
    run(Path(sys.argv[1]).resolve(strict=True))
