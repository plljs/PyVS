"""Focused stdlib unit tests for the CAD failures observed in the user session."""
import json
import os
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import MagicMock, patch

ROOT = Path(__file__).resolve().parents[1] / 'crates/poem-gui/resources'
sys.path.insert(0, str(ROOT / 'mcp/kicad/python'))
sys.path.insert(0, str(ROOT / 'kicad/bin/Lib/site-packages'))
sys.modules['pcbnew'] = MagicMock()
os.environ['KICAD_SKIP_SYMBOL_WARMUP'] = '1'
from utils.kicad_process import KiCADProcessManager as Manager
from commands.schematic_handlers import SchematicHandlersMixin
from kicad_api.ipc_backend import IPCBackend

class ContractTests(unittest.TestCase):
    def test_flat_usb_symbol_is_not_replaced_with_a_resistor(self):
        iface = SchematicHandlersMixin()
        iface._reload_kicad_schematic = lambda: None
        with tempfile.TemporaryDirectory() as directory:
            schematic = str(Path(directory) / 'test.kicad_sch')
            with patch('commands.dynamic_symbol_loader.DynamicSymbolLoader.add_component') as add:
                result = iface._handle_add_schematic_component(dict(schematicPath=schematic,
                    reference='J1', symbol='Connector:USB_C_Receptacle', x=88.9, y=88.9))
                self.assertTrue(result['success'], result)
                self.assertEqual(add.call_args.args[1:3], ('Connector', 'USB_C_Receptacle'))
                self.assertEqual(add.call_args.kwargs['reference'], 'J1')

    def test_string_component_reports_a_domain_error(self):
        result = SchematicHandlersMixin()._handle_add_schematic_component({'schematicPath': 'test', 'component': 'json text'})
        self.assertFalse(result['success'])
        self.assertIn('object', result['message'])

    def test_custom_config_home_preserves_preferences(self):
        with tempfile.TemporaryDirectory() as directory:
            config = Path(directory) / '10.0/kicad_common.json'
            config.parent.mkdir()
            config.write_text(json.dumps({'custom_preference': 'keep', 'api': {'enable_server': False}}), encoding='utf-8')
            with patch.dict(os.environ, {'KICAD_CONFIG_HOME': directory, 'APPDATA': directory}), patch('platform.system', return_value='Windows'):
                self.assertTrue(Manager._ensure_windows_ipc_enabled())
                data = json.loads(config.read_text(encoding='utf-8'))
                self.assertEqual(data['custom_preference'], 'keep')
                self.assertTrue(data['api']['enable_server'])
                self.assertFalse(Manager._ensure_windows_ipc_enabled())

    def test_invalid_config_is_not_overwritten(self):
        with tempfile.TemporaryDirectory() as directory:
            config = Path(directory) / '10.0/kicad_common.json'
            config.parent.mkdir()
            config.write_text('{broken', encoding='utf-8')
            with patch.dict(os.environ, {'KICAD_CONFIG_HOME': directory, 'APPDATA': directory}), patch('platform.system', return_value='Windows'):
                self.assertFalse(Manager._ensure_windows_ipc_enabled())
                self.assertEqual(config.read_text(encoding='utf-8'), '{broken')
                self.assertFalse(Manager.ipc_config_diagnostics['enabled'])

    def test_alive_launched_editor_is_detected_if_snapshot_misses_it(self):
        process = MagicMock()
        process.poll.return_value = None
        with patch.object(Manager, 'launched_editors', {12345: (process, 'pcbnew.exe')}), patch.object(Manager, '_windows_list_processes', return_value=[]), patch('platform.system', return_value='Windows'):
            self.assertIn(12345, Manager.get_running_pids())
            self.assertEqual(Manager.get_process_info()[0]['pid'], '12345')
            process.poll.return_value = 0
            self.assertNotIn(12345, Manager.get_running_pids())
            self.assertEqual(Manager.get_process_info(), [])

    def test_explicit_ipc_endpoint_has_priority(self):
        backend = IPCBackend()
        with patch.dict(os.environ, {'KICAD_API_SOCKET': 'ipc://explicit-test-endpoint'}), patch.object(backend, '_open_with_timeout', return_value=(MagicMock(), 0.01)) as dial, patch.object(backend, '_get_kicad_version', return_value='10.0'):
            self.assertTrue(backend.connect())
            self.assertEqual(dial.call_args.args[1], 'ipc://explicit-test-endpoint')

if __name__ == '__main__':
    unittest.main(verbosity=2)
