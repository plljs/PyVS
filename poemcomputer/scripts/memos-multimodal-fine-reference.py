"""Run original MultiModalStruct fine methods with deterministic providers."""
import ast
import concurrent.futures
import copy
import hashlib
import json
import re
import sys
import traceback
import uuid
from pathlib import Path
from types import SimpleNamespace
if sys.version_info < (3,10):
    raise RuntimeError("Python >=3.10 is required")
root = Path(r"C:\Users\ljs\Downloads\MemOS-main\src\memos")
source = (root/"mem_reader/multi_modal_struct.py").read_text(encoding="utf-8")
simple = (root/"mem_reader/simple_struct.py").read_text(encoding="utf-8")
class Metadata(SimpleNamespace):
    def __getattr__(self, name): return None
class Item:
    def __init__(self,memory,metadata,id=None):
        self.id,self.memory,self.metadata=id or str(uuid.uuid4()),memory,metadata
class H:
    MEMORY_VERSION_PREPARE_UPDATES="prepare"
    MEMORY_VERSION_APPLY_UPDATES="apply"
    MEMORY_ITEMS_AFTER_FINE_EXTRACT="after"
ns=dict(json=json,re=re,concurrent=concurrent,traceback=traceback,
        TextualMemoryItem=Item,TreeNodeTextualMemoryMetadata=Metadata,SourceMessage=Metadata,
        ContextThreadPoolExecutor=concurrent.futures.ThreadPoolExecutor,timed=lambda f:f,H=H,
        trigger_single_hook=lambda *a,**k:None,trigger_hook=lambda *a,**k:None,
        logger=SimpleNamespace(info=lambda *a,**k:None,error=lambda *a,**k:None,warning=lambda *a,**k:None))
def execute(nodes):
    module=ast.Module(body=[ast.ImportFrom(module="__future__",names=[ast.alias(name="annotations")],level=0)]+nodes,type_ignores=[])
    exec(compile(ast.fix_missing_locations(module),"unchanged-upstream","exec"),ns)
for path,names in [("mem_reader/utils.py",{"derive_key","parse_json_result"}),
                   ("mem_reader/read_multi_modal/utils.py",{"detect_lang"})]:
    execute([node for node in ast.parse((root/path).read_text(encoding="utf-8")).body if isinstance(node,ast.FunctionDef) and node.name in names])
exec((root/"templates/mem_reader_prompts.py").read_text(encoding="utf-8"),ns)
prompt_keys=["SIMPLE_STRUCT_MEM_READER_PROMPT","SIMPLE_STRUCT_MEM_READER_EXAMPLE","SIMPLE_STRUCT_DOC_READER_PROMPT","GENERAL_STRUCT_STRING_READER_PROMPT","CUSTOM_TAGS_INSTRUCTION"]
prompts={key+suffix:ns[key+suffix] for key in prompt_keys for suffix in ["","_ZH"]}
Path("crates/poem-memory/third_party/memos/multimodal-reader-prompts.json").write_text(json.dumps(prompts,ensure_ascii=False,indent=2),encoding="utf-8")
ns["PROMPT_DICT"]={kind:{lang:ns[key+suffix] for lang,suffix in [("en",""),("zh","_ZH")]} for kind,key in [("chat","SIMPLE_STRUCT_MEM_READER_PROMPT"),("doc","SIMPLE_STRUCT_DOC_READER_PROMPT"),("general_string","GENERAL_STRUCT_STRING_READER_PROMPT"),("custom_tags","CUSTOM_TAGS_INSTRUCTION")]}
ns["PROMPT_DICT"]["chat"].update(en_example=ns["SIMPLE_STRUCT_MEM_READER_EXAMPLE"],zh_example=ns["SIMPLE_STRUCT_MEM_READER_EXAMPLE_ZH"])
parent=next(node for node in ast.parse(simple).body if isinstance(node,ast.ClassDef) and node.name=="SimpleStructMemReader")
parent.body=[node for node in parent.body if isinstance(node,ast.FunctionDef) and node.name=="_make_memory_item"]
parent.bases=[]
execute([parent])
cls=next(node for node in ast.parse(source).body if isinstance(node,ast.ClassDef))
names={"_get_llm_response","_determine_prompt_type","_get_maybe_merged_memory","_process_string_fine","_relate_preceding_following_rawfile_memories"}
cls.body=[node for node in cls.body if isinstance(node,ast.FunctionDef) and node.name in names]
execute([cls])
file_cls=next(node for node in ast.parse((root/"mem_reader/read_multi_modal/file_content_parser.py").read_text(encoding="utf-8")).body if isinstance(node,ast.ClassDef))
file_cls.body=[node for node in file_cls.body if isinstance(node,ast.FunctionDef) and node.name=="create_source"]
file_cls.bases=[]
execute([file_cls])

def raw(text="raw",sources=None,**extra):
    return dict(memory=text,metadata=dict(sources=sources if sources is not None else [dict(type="chat",role="user",content=text)],**extra))
def response(records,**kwargs):return json.dumps(dict(**{"memory list":records},**kwargs),ensure_ascii=False)
cases=[
 dict(name="chat_normalized_type",raw=raw(),response=response([dict(value=" fact ",memory_type="pref",tags=["a"],merged_from=["old"])],summary="summary"),tags=["a'b","brace {x}"]),
 dict(name="source_language_wins",raw=raw("English",[dict(type="chat",role="user",lang="zh",content="English")]),response=response([dict(value="事实",key="标题",memory_type="长期记忆")]),remove_example=True),
 dict(name="general_string",raw=raw("text",[dict(type="doc",content="text")]),response=response([dict(value="note")],summary="sum")),
 dict(name="document_single",raw=raw("doc",[dict(type="file",role="user",file_info=dict(filename="f.md",file_data="original"))],file_ids=["f1",None,"f2"]),response=json.dumps(dict(value=" trimmed ",key="key",tags=["file"],summary="summary")),save_rawfile=True),
 dict(name="empty_sources_chat",raw=raw(sources=[]),response="{}"),
 dict(name="invalid_json_no_fallback",raw=raw(),response="invalid"),
 dict(name="generation_exception_fallback",raw=raw("source truth"),response=dict(error=True)),
 dict(name="partial_embed_failure",raw=raw(),response=response([dict(value="bad",key="bad"),dict(value="good",key="good")]),embed_failure="bad"),
 dict(name="context_and_files",raw=raw(file_ids=["f1","f1"]),response=response([dict(value="fact",key="fact")]),context=dict(manager_user_id="manager",project_id="project")),
 dict(name="version_unavailable_normal",raw=raw(),response=response([dict(value="fact",merged_from=["old"])]),version_enabled=True),
 dict(name="blank_raw",raw=raw(" \n"),response="unused"),
 dict(name="no_record_value",raw=raw(),response=response([dict(tags=[]),dict(value="fact",key="ok")])),
]
fields=["user_id","session_id","memory_type","status","tags","key","embedding","sources","background","confidence","type","info","file_ids","manager_user_id","project_id","summary_ids","preceding_id","following_id"]
def plain(value):
    if isinstance(value,SimpleNamespace):return {k:plain(v) for k,v in vars(value).items()}
    if isinstance(value,list):return [plain(v) for v in value]
    if isinstance(value,dict):return {k:plain(v) for k,v in value.items()}
    return value
for case in cases:
    calls,embeddings=[],[]
    class Model:
        def generate(self,messages):
            calls.append(messages[0]["content"])
            if isinstance(case["response"],dict):raise RuntimeError("fixture failure")
            return case["response"]
    class Embedder:
        def embed(self,texts):
            embeddings.extend(texts)
            if case.get("embed_failure") in texts:raise RuntimeError("fixture failure")
            return [[float(len(text)),1.] for text in texts]
    reader=ns["MultiModalStructMemReader"].__new__(ns["MultiModalStructMemReader"])
    reader.llm,reader.embedder,reader.config=Model(),Embedder(),SimpleNamespace(remove_prompt_example=case.get("remove_example",False))
    reader.memory_version_switch="on" if case.get("version_enabled") else "off"
    reader.save_rawfile=case.get("save_rawfile",False)
    reader.multi_modal_parser=SimpleNamespace(file_content_parser=ns["FileContentParser"]())
    metadata=copy.deepcopy(case["raw"]["metadata"])
    metadata["sources"]=[Metadata(**source) for source in metadata["sources"]]
    result=reader._process_string_fine([Item(case["raw"]["memory"],Metadata(**metadata))],dict(user_id="u",session_id="s",origin="fixture"),case.get("tags",[]),user_context=SimpleNamespace(**case["context"]) if case.get("context") else None)
    ids={item.id:f"item:{index}" for index,item in enumerate(result)}
    normalized=[]
    for item in result:
        metadata={field:plain(getattr(item.metadata,field,None)) for field in fields}
        for field in ["preceding_id","following_id"]:
            if metadata[field] in ids:metadata[field]=ids[metadata[field]]
        if metadata["summary_ids"]:metadata["summary_ids"]=[ids[id] for id in metadata["summary_ids"]]
        normalized.append(dict(memory=item.memory,metadata=metadata))
    case.update(expected=normalized,prompts=calls,embeddings=embeddings)
Path("crates/poem-memory/tests/fixtures/multimodal_fine_reference.json").write_text(json.dumps(dict(source_sha256=hashlib.sha256(source.encode()).hexdigest(),cases=cases),ensure_ascii=False,indent=2),encoding="utf-8")
print(f"Generated {len(cases)} original fine string scenarios and bundled original prompts")
