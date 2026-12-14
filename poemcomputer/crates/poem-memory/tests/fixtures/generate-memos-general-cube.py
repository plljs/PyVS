"""Execute upstream local cube/config/naive lifecycle; external model constructors are inert."""
import ast
import json
import logging
import pathlib
import runpy
import tempfile
import typing

here=pathlib.Path(__file__).parent
item_context=runpy.run_path(str(here/"generate-memos-preference-model.py"))
root=pathlib.Path(r"C:/Users/ljs/Downloads/MemOS-main/src/memos")
class ConfigurationError(Exception): pass
class MemCubeError(Exception): pass
def execute(relative,module,seeds=None,classes=None):
    tree=ast.parse((root/relative).read_text(encoding="utf-8"))
    tree.body=[node for node in tree.body if not (isinstance(node,ast.ImportFrom) and (node.module or "").startswith("memos")) and (classes is None or isinstance(node,(ast.Import,ast.ImportFrom)) or isinstance(node,ast.ClassDef) and node.name in classes)]
    tree=ast.fix_missing_locations(item_context["Unions"]().visit(tree))
    namespace={"__name__":module,"Union":typing.Union,"get_logger":logging.getLogger,"ConfigurationError":ConfigurationError,"MemCubeError":MemCubeError}
    namespace.update(seeds or {})
    exec(compile(tree,str(root/relative),"exec"),namespace)
    return namespace
base=execute("configs/base.py","memos.configs.base")["BaseConfig"]
rate=execute("configs/llm_rate_limit.py","memos.configs.llm_rate_limit",{"BaseConfig":base})["LLMRateLimitConfig"]
llm=execute("configs/llm.py","memos.configs.llm",{"BaseConfig":base,"LLMRateLimitConfig":rate})["LLMConfigFactory"]
embedder=execute("configs/embedder.py","memos.configs.embedder",{"BaseConfig":base})["EmbedderConfigFactory"]
graph=execute("configs/graph_db.py","memos.configs.graph_db",{"BaseConfig":base,"VectorDBConfigFactory":base})["GraphDBConfigFactory"]
unused={name:base for name in ["GeneralTextMemoryConfig","SimpleTreeTextMemoryConfig","TreeTextMemoryConfig","PreferenceTextMemoryConfig","KVCacheMemoryConfig","LoRAMemoryConfig","MemFeedbackConfig"]}
memory=execute("configs/memory.py","memos.configs.memory",{"BaseConfig":base,"LLMConfigFactory":llm,"EmbedderConfigFactory":embedder,"GraphDBConfigFactory":graph,"RerankerConfigFactory":base,"InternetRetrieverConfigFactory":base,**unused}, {"BaseMemoryConfig","UninitializedMemoryConfig","BaseTextMemoryConfig","NaiveTextMemoryConfig","TreeTextMemoryConfig","MemoryConfigFactory"})
cube_config=execute("configs/mem_cube.py","memos.configs.mem_cube",{"BaseConfig":base,"MemoryConfigFactory":memory["MemoryConfigFactory"]})["GeneralMemCubeConfig"]
class LLMFactory:
    @staticmethod
    def from_config(config): return object()
naive=execute("memories/textual/naive.py","memos.memories.textual.naive",{"BaseTextMemory":object,"NaiveTextMemoryConfig":memory["NaiveTextMemoryConfig"],"LLMFactory":LLMFactory,"MessageList":list,"TextualMemoryItem":item_context["namespace"]["TextualMemoryItem"],"TextualMemoryMetadata":item_context["namespace"]["TextualMemoryMetadata"],"datetime":item_context["FrozenDatetime"]})["NaiveTextMemory"]
class MemoryFactory:
    @staticmethod
    def from_config(config):
        assert config.backend=="naive_text"
        return naive(config.config)
def schema(path):return json.loads(pathlib.Path(path).read_text(encoding="utf-8"))["model_schema"]
utils=execute("mem_cube/utils.py","memos.mem_cube.utils",{"GeneralMemCubeConfig":cube_config})
general=execute("mem_cube/general.py","memos.mem_cube.general",{"GeneralMemCubeConfig":cube_config,"BaseMemCube":object,"MemoryFactory":MemoryFactory,"get_json_file_model_schema":schema,"merge_config_with_default":utils["merge_config_with_default"],"download_repo":utils["download_repo"],"BaseTextMemory":object,"BaseActMemory":object,"BaseParaMemory":object})["GeneralMemCube"]
timestamp=item_context["timestamp"]
identity="12345678-1234-1234-1234-123456789abc"
naive_config={"backend":"naive_text","config":{"extractor_llm":{"backend":"ollama","config":{"model_name_or_path":"extractor"}}}}
inputs=[{"user_id":"alice","cube_id":"one"}, {"user_id":"alice","cube_id":"one","text_mem":naive_config}, {"user_id":"alice","cube_id":"one","config_filename":"cube.json","text_mem":{**naive_config,"config":{**naive_config["config"],"memory_filename":"facts.json"}}}]
cases=[]
for fields in inputs:
    config=cube_config(**fields)
    cube=general(config)
    if cube.text_mem:
        cube.text_mem.add([{"id":identity,"memory":"user likes tea","metadata":{"user_id":"alice","updated_at":timestamp,"info":{"keep":None}}}])
    with tempfile.TemporaryDirectory() as directory:
        path=pathlib.Path(directory)/"dump"
        cube.dump(str(path))
        dumped=json.loads((path/config.config_filename).read_text(encoding="utf-8"))
        contents=json.loads((path/config.text_mem.config.memory_filename).read_text(encoding="utf-8")) if cube.text_mem else None
        cases.append({"input":fields,"config":dumped,"memory":contents})
existing=cube_config(**inputs[1])
defaults=cube_config(user_id="bob",cube_id="other",text_mem={**naive_config,"config":{**naive_config["config"],"extractor_llm":{"backend":"ollama","config":{"model_name_or_path":"new-extractor"}}}})
merged=utils["merge_config_with_default"](existing,defaults)
graph_merges=[]
old_graph={"backend":"neo4j","config":{"uri":"bolt://old","user":"old-user","password":"old-password","db_name":"alice-db","auto_create":True,"use_multi_db":True,"user_name":"alice"}}
new_graphs=[{"backend":"neo4j","config":{"uri":"bolt://new","user":"new-user","password":"new-password","db_name":"shared-db","auto_create":False,"use_multi_db":False,"user_name":"default"}}, {"backend":"neo4j","config":{"uri":"bolt://new","user":"new-user","password":"new-password","db_name":"default-db","auto_create":False,"use_multi_db":True,"user_name":"default"}}, {"backend":"polardb","config":{"host":"postgres","user":"new-user","password":"new-password","db_name":"new-db","auto_create":False,"use_multi_db":False,"user_name":"default"}}]
def tree_config(graph):
    return {"backend":"tree_text","config":{"extractor_llm":{"backend":"ollama","config":{"model_name_or_path":"model"}},"dispatcher_llm":{"backend":"ollama","config":{"model_name_or_path":"dispatcher"}},"embedder":{"backend":"ollama","config":{"model_name_or_path":"embed"}},"graph_db":graph}}
for new_graph in new_graphs:
    old=cube_config(user_id="alice",cube_id="old-cube",text_mem=tree_config(old_graph))
    new=cube_config(user_id="bob",cube_id="new-cube",text_mem=tree_config(new_graph))
    result=utils["merge_config_with_default"](old,new)
    graph_merges.append({"existing":old.model_dump(mode="json"),"default":new.model_dump(mode="json"),"expected":result.model_dump(mode="json")})
output={"source":str(root/"mem_cube/general.py"),"adapter":"Original BaseConfig/GeneralMemCubeConfig/naive/GeneralMemCube methods executed; unused backends omitted, external LLM construction inert; Python3.9 unions adapted.","pydantic":item_context["pydantic"].__version__,"default_cube_id_shared":cube_config().cube_id==cube_config().cube_id,"cases":cases,"merge":{"existing":existing.model_dump(mode="json"),"default":defaults.model_dump(mode="json"),"expected":merged.model_dump(mode="json")},"graph_merges":graph_merges}
(here/"memos-general-cube.json").write_text(json.dumps(output,ensure_ascii=False,indent=2)+"\n",encoding="utf-8")
