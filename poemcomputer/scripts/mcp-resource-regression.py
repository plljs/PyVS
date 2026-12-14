"""Regression tests for the read-only CAD MCP resource in an installed plugin."""
from pathlib import Path
import ast
import asyncio
import json
import sys
import types
import unittest
from unittest.mock import Mock


if len(sys.argv) != 2:
    raise SystemExit("usage: python scripts/mcp-resource-regression.py <extracted-plugin-root>")

root = Path(sys.argv[1]).resolve()
source = root / "mcp" / "cad-mcp" / "src" / "server.py"
controller_source = root / "mcp" / "cad-mcp" / "src" / "cad_controller.py"


class ResourceTests(unittest.TestCase):
    def load(self, com, service):
        tree = ast.parse(source.read_text(encoding="utf-8"))
        node = next(n for n in tree.body if isinstance(n, ast.AsyncFunctionDef) and n.name == "current_drawing")
        node.decorator_list = []
        namespace = {"asyncio": asyncio, "json": json, "com": com, "cad_service": service}
        exec(compile(ast.Module(body=[node], type_ignores=[]), str(source), "exec"), namespace)
        return namespace["current_drawing"]

    def test_resource_does_not_launch_or_create_drawing(self):
        controller = types.SimpleNamespace(is_running=Mock(return_value=False), get_drawing_stats=Mock())
        service = types.SimpleNamespace(controller=controller, drawing_state={}, start_cad=Mock())

        async def com(fn, *args):
            return fn(*args)

        result = json.loads(asyncio.run(self.load(com, service)()))
        self.assertFalse(result["running"])
        controller.is_running.assert_called_once_with(False)
        service.start_cad.assert_not_called()
        controller.get_drawing_stats.assert_not_called()

    def test_busy_resource_reports_status_without_retry_or_launch(self):
        service = types.SimpleNamespace(controller=types.SimpleNamespace(is_running=Mock()), drawing_state={}, start_cad=Mock())
        calls = []

        async def com(fn, *args):
            calls.append(1)
            raise asyncio.TimeoutError()

        result = json.loads(asyncio.run(self.load(com, service)()))
        self.assertIsNone(result["running"])
        self.assertEqual(len(calls), 1)
        service.start_cad.assert_not_called()

    def test_read_only_detection_never_adds_document(self):
        tree = ast.parse(controller_source.read_text(encoding="utf-8"))
        cls = next(n for n in tree.body if isinstance(n, ast.ClassDef) and n.name == "CADController")
        node = next(n for n in cls.body if isinstance(n, ast.FunctionDef) and n.name == "is_running")
        documents = types.SimpleNamespace(Count=0)
        app = types.SimpleNamespace(Documents=documents)
        namespace = {
            "pythoncom": types.SimpleNamespace(CoInitialize=lambda: None),
            "win32com": types.SimpleNamespace(client=types.SimpleNamespace(GetActiveObject=lambda _: app)),
            "logger": Mock(),
        }
        exec(compile(ast.Module(body=[node], type_ignores=[]), str(controller_source), "exec"), namespace)
        instance = types.SimpleNamespace(
            app=None,
            doc=None,
            _call=lambda fn, *args: fn(*args),
            _get_app_info=lambda: (["AutoCAD.Application"], "AutoCAD"),
            _call_attr=Mock(),
        )
        self.assertFalse(namespace["is_running"](instance, False))
        instance._call_attr.assert_not_called()


if __name__ == "__main__":
    unittest.main()
