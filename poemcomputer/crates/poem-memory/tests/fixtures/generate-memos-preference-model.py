"""Execute original Pydantic models; adapt only Python 3.10 union syntax for 3.9."""
import ast
import json
import pathlib
import typing
import pydantic
from datetime import datetime

source = pathlib.Path(r"C:/Users/ljs/Downloads/MemOS-main/src/memos/memories/textual/item.py")
class Unions(ast.NodeTransformer):
    def visit_BinOp(self, node):
        if isinstance(node.op, ast.BitOr):
            return ast.copy_location(ast.Subscript(value=ast.Name(id="Union", ctx=ast.Load()), slice=ast.Tuple(elts=[self.visit(node.left), self.visit(node.right)], ctx=ast.Load()), ctx=ast.Load()), node)
        return self.generic_visit(node)
    def visit_Call(self, node):
        if isinstance(node.func, ast.Name) and node.func.id == "isinstance" and len(node.args) == 2 and isinstance(node.args[1], ast.BinOp):
            def flatten(value):
                return flatten(value.left) + flatten(value.right) if isinstance(value, ast.BinOp) and isinstance(value.op, ast.BitOr) else [value]
            node.args[1] = ast.Tuple(elts=flatten(node.args[1]), ctx=ast.Load())
        return self.generic_visit(node)
module = ast.fix_missing_locations(Unions().visit(ast.parse(source.read_text(encoding="utf-8"))))
namespace = {"Union": typing.Union}
exec(compile(module, str(source), "exec"), namespace)
timestamp = "2026-10-14T12:34:56.123456"
class FrozenDatetime(datetime):
    @classmethod
    def now(cls):
        return datetime.fromisoformat(timestamp)
namespace["datetime"] = FrozenDatetime
inputs = [{}, {"preference_type":"implicit_preference", "score":"0.75", "embedding":["0.5", True], "created_at":None, "original_text":"tea", "custom":{"null":None}}, {"sources":42, "memory_type":"custom", "file_ids":False, "history":[{"memory":"old", "created_at":None}]}]
cases = []
for fields in inputs:
    fields = dict(fields, updated_at=timestamp)
    model = namespace["PreferenceTextualMemoryMetadata"](**fields)
    item = namespace["TextualMemoryItem"](id="12345678-1234-1234-1234-123456789abc", memory="preference", metadata=model)
    dumped = item.to_dict()
    case = {"input":fields, "expected":model.model_dump(), "dict":model.model_dump(exclude_none=True), "item":dumped}
    try:
        case["reloaded"] = namespace["TextualMemoryItem"].from_dict(dumped).to_dict()
    except (pydantic.ValidationError, TypeError):
        case["reload_reject"] = True
    cases.append(case)
invalid = [{"preference_type":None}, {"preference_type":"other"}, {"dialog_id":42}, {"original_text":False}, {"preference":[]}, {"created_at":42}, {"mem_cube_id":False}, {"score":{}}, {"embedding":[None]}]
for value in invalid:
    try:
        namespace["PreferenceTextualMemoryMetadata"](**value)
    except pydantic.ValidationError:
        pass
    else:
        raise AssertionError(value)
output = {"source":str(source), "pydantic":pydantic.__version__, "adapter":"annotation unions/isinstance union tuple for Python 3.9; original model and validators executed", "timestamp":timestamp, "cases":cases, "invalid":invalid}
pathlib.Path(__file__).with_name("memos-preference-model.json").write_text(json.dumps(output, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
