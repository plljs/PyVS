from pathlib import Path
import ast,sys,time,types,unittest,typing
from unittest.mock import patch
root=Path(__file__).resolve().parents[1]/'crates/poem-gui/resources'
sys.path.insert(0,str(root/'mcp/kicad/python'))
from kicad_api.ipc_backend import IPCBackend
from kicad_api.base import ConnectionError
class StartupTests(unittest.TestCase):
 def test_ipc_socket_fallbacks_share_one_budget(self):
  backend=IPCBackend();attempts=[]
  def stalled(*args):
   attempts.append(args[-1]);time.sleep(0.03);raise TimeoutError('stalled native dial')
  with patch.dict(sys.modules,{'kipy':types.SimpleNamespace(KiCad=object)}),patch('kicad_api.ipc_backend.IPC_CONNECT_TIMEOUT_S',0.01),patch.object(backend,'_open_with_timeout',side_effect=stalled):
   with self.assertRaises(ConnectionError):backend.connect()
  self.assertEqual(len(attempts),1)
 def test_unknown_cad_type_never_falls_back_to_autocad(self):
  tree=ast.parse((root/'mcp/cad-mcp/src/cad_controller.py').read_text(encoding='utf-8'))
  method=next(node for cls in tree.body if isinstance(cls,ast.ClassDef) and cls.name=='CADController' for node in cls.body if isinstance(node,ast.FunctionDef) and node.name=='_get_app_info')
  namespace={'Tuple':typing.Tuple,'List':typing.List};exec(compile(ast.Module(body=[method],type_ignores=[]),'cad-controller-method','exec'),namespace)
  with self.assertRaises(ValueError):namespace['_get_app_info'](types.SimpleNamespace(cad_type='textcad'))
  self.assertEqual(namespace['_get_app_info'](types.SimpleNamespace(cad_type='AUTOCAD'))[0],['AutoCAD.Application'])
unittest.main()
