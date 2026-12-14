"""Independent Python UUID/model rendering oracle using the original upstream models."""
import json
import pathlib
import runpy
import unicodedata
import uuid

here = pathlib.Path(__file__).parent
context = runpy.run_path(str(here / "generate-memos-preference-model.py"))
models = context["namespace"]
timestamp = context["timestamp"]
canonical = "12345678-1234-1234-1234-123456789abc"
hexadecimal = canonical.replace("-", "")
ids = [canonical, hexadecimal.upper(), "{{}" + hexadecimal + "}{{", "urn:uuid:" + canonical,
       "uuid:" + hexadecimal[:7] + "urn:" + hexadecimal[7:], "-".join(hexadecimal),
       "+" + "1" * 31, "0x" + "1" * 30, "0x_" + "1" * 29, "1_" + "1" * 30,
       " " + "1" * 30 + " ", "-" + "1" * 32,
       "URN:UUID:" + canonical, "[" + hexadecimal + "]", "1__" + "1" * 29,
       "1" * 31 + "_", "1" * 31, "1" * 33, "g" * 32, "0x" + "1" * 29,
       "+" * 32, " " * 32, "٠x" + "١" * 30,
       "\x1c" + "1" * 30 + "\x1f"]
ids.extend(chr(code + 1) * 32 for code in range(0x110000)
           if unicodedata.category(chr(code)) == "Nd" and unicodedata.decimal(chr(code)) == 0)
ids.extend(chr(code) + "1" * 30 + chr(code) for code in range(0x110000) if chr(code).isspace())
uuid_cases = []
for identity in ids:
    case = {"id": identity}
    try:
        uuid.UUID(identity)
        item = models["TextualMemoryItem"](id=identity, memory="fact", metadata={"updated_at":timestamp})
        case["expected"] = item.to_dict()
    except (ValueError, TypeError):
        case["reject"] = True
    uuid_cases.append(case)

render_cases = []
inputs = [{}, {"updated_at":None, "info":{"z":None,"a":True}, "custom":[None,"it's tea", "both'\"quotes"]},
          {"confidence":1e-5, "version":2, "history":[{"memory":"old", "created_at":None,"timespec":{"z":None,"a":"now"}}]},
          {"embedding":[1.0,2.0],"score":1e20,"dialog_id":"dialog", "extra_null":None},
          {"custom":{"spaces":"\u00a0\u200b\u2028\ue000\u0378中文🐈", "floats":[0.0,-0.0,1e-4,1e-5,1e-6,1e-7,1e15,1e16,1e20,1.23456789e-5]}},
          {"sources":[{"content":"tea","message_id":None,"custom":{"keep":None}}]}]
for name in ["TextualMemoryMetadata", "TreeNodeTextualMemoryMetadata", "SearchedTreeNodeTextualMemoryMetadata", "PreferenceTextualMemoryMetadata", "SourceMessage", "ArchivedTextualMemory"]:
    for fields in inputs:
        fields = dict(fields)
        if name not in ["SourceMessage", "ArchivedTextualMemory"]:
            fields.setdefault("updated_at", timestamp)
        if name in ["TreeNodeTextualMemoryMetadata", "SearchedTreeNodeTextualMemoryMetadata", "ArchivedTextualMemory"]:
            fields.setdefault("created_at", timestamp)
        model = models[name](**fields)
        case = {"model":name, "input":fields, "str":str(model), "dump":model.model_dump(), "dict":model.model_dump(exclude_none=True)}
        if name not in ["SourceMessage", "ArchivedTextualMemory"]:
            item = models["TextualMemoryItem"](id=canonical, memory="fact", metadata=model)
            case["item_str"] = str(item)
            case["item_dict"] = item.to_dict()
            case["reloaded"] = models["TextualMemoryItem"].from_dict(item.to_dict()).to_dict()
        render_cases.append(case)
output = {"source":str(context["source"]), "pydantic":context["pydantic"].__version__, "python_uuid":"3.9 uuid.UUID", "unicode":unicodedata.unidata_version, "timestamp":timestamp, "uuid_cases":uuid_cases, "render_cases":render_cases}
(here / "memos-item-lexical-render.json").write_text(json.dumps(output, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
