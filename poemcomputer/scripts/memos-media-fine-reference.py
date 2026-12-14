"""Execute unchanged upstream ImageParser/FileContentParser AST methods with controlled IO/model/embedder."""
import ast, concurrent.futures, hashlib, json, re, uuid, os
from pathlib import Path
from types import SimpleNamespace as NS
root=Path(r'C:\Users\ljs\Downloads\MemOS-main\src\memos')
class Meta(NS):
    def __getattr__(self,key):return None
class Item:
    def __init__(self,memory,metadata):self.memory,self.metadata,self.id=memory,metadata,str(uuid.uuid4())
ns=dict(json=json,re=re,os=os,TextualMemoryItem=Item,TreeNodeTextualMemoryMetadata=Meta,SourceMessage=Meta,BaseMessageParser=object,
    ContextThreadPoolExecutor=concurrent.futures.ThreadPoolExecutor,concurrent=concurrent,tqdm=lambda values,**kw:values,
    logger=NS(warning=lambda *a:None,error=lambda *a:None,info=lambda *a:None,debug=lambda *a:None))
def execute(nodes):
    tree=ast.Module(body=[ast.ImportFrom(module='__future__',names=[ast.alias(name='annotations')],level=0)]+nodes,type_ignores=[])
    exec(compile(ast.fix_missing_locations(tree),'unchanged-upstream','exec'),ns)
for path,names in [('mem_reader/read_multi_modal/base.py',{'_derive_key'}),('mem_reader/read_multi_modal/utils.py',{'detect_lang','parse_json_result'})]:
    execute([n for n in ast.parse((root/path).read_text(encoding='utf-8')).body if isinstance(n,ast.FunctionDef) and n.name in names])
exec((root/'templates/mem_reader_prompts.py').read_text(encoding='utf-8'),ns)
ns['DOC_PROMPT_DICT']={'doc':{'en':ns['SIMPLE_STRUCT_DOC_READER_PROMPT'],'zh':ns['SIMPLE_STRUCT_DOC_READER_PROMPT_ZH']},'custom_tags':{'en':ns['CUSTOM_TAGS_INSTRUCTION'],'zh':ns['CUSTOM_TAGS_INSTRUCTION_ZH']}}
hashes={}
for filename,methods in [('image_parser.py',{'create_source','parse_fine','_parse_json_result','_create_memory_item'}),('file_content_parser.py',{'create_source','parse_fine','_get_doc_llm_response'})]:
    text=(root/'mem_reader/read_multi_modal'/filename).read_text(encoding='utf-8');hashes[filename]=hashlib.sha256(text.encode()).hexdigest()
    cls=next(n for n in ast.parse(text).body if isinstance(n,ast.ClassDef));cls.bases=[];cls.body=[n for n in cls.body if isinstance(n,ast.FunctionDef) and n.name in methods];execute([cls])
cases=[
 dict(name='image_normalize_skip',kind='image',response=json.dumps({'memory list':[{'value':' fact ','memory_type':'用户记忆','tags':['IMAGE']},{'value':'bad','tags':[3]},{'value':'  '},{'value':'second','memory_type':'strange'}],'summary':'background'},ensure_ascii=False)),
 dict(name='image_summary',kind='image',response='{"summary":"actual summary"}'),
 dict(name='image_default_summary',kind='image',response='{"unused":true}'),
 dict(name='image_invalid',kind='image',response='invalid'),
 dict(name='image_empty',kind='image',response=''),
 dict(name='image_exception',kind='image',response=None),
 dict(name='image_embedding_partial',kind='image',response='{"memory list":[{"value":"bad"},{"value":"good"}]}',embed_fail='bad'),
 dict(name='image_wrong_list_string',kind='image',response='{"memory list":"not an array","summary":"must not become fallback"}'),
 dict(name='image_chinese_context',kind='image',response='{"summary":"中文描述"}',contexts=['用户喜欢中国画'],language='en'),
 dict(name='file_normal',kind='file',chunks=['document chunk'],response='{"memory list":[{"value":" fact ","key":"heading","tags":["doc"],"memory_type":"UserMemory"}]}'),
 dict(name='file_invalid',kind='file',chunks=['document chunk'],response='invalid'),
 dict(name='file_no_llm',kind='file',chunks=['document chunk'],response='unused',no_llm=True),
 dict(name='file_partial_then_failure',kind='file',chunks=['document chunk'],response='{"memory list":[{"value":"first"},{"value":3}]}'),
 dict(name='file_whitespace',kind='file',chunks=[' \n'],response='unused'),
]
def projection(item):
    m=item.metadata
    result={k:getattr(m,k) for k in ['memory_type','tags','key','background','info']}
    result.update(memory=item.memory,source_type=m.sources[0].type,source_content=m.sources[0].content)
    if m.sources[0].lang:result['source_lang']=m.sources[0].lang
    return result
for case in cases:
    calls=[];embeds=[]
    class Model:
        def generate(self,messages):
            calls.append(messages)
            if case['response'] is None:raise RuntimeError('controlled model failure')
            return case['response']
    class Embedder:
        def embed(self,texts):
            embeds.extend(texts)
            if case.get('embed_fail') in texts:raise RuntimeError('controlled embed failure')
            return [[len(text),1.] for text in texts]
    info=dict(user_id='u',session_id='s',origin='trusted');context=Meta(manager_user_id='manager',project_id='project')
    if case['kind']=='image':
        parser=ns['ImageParser']();parser.llm=Model();parser.embedder=Embedder()
        message={'type':'image_url','image_url':{'url':'https://example.test/image.png','detail':'high'}}
        items=parser.parse_fine(message,info,context_items=[NS(memory=s) for s in case.get('contexts',[])],lang=case.get('language'),user_context=context)
    else:
        parser=ns['FileContentParser']();parser.llm=None if case.get('no_llm') else Model();parser.embedder=Embedder();parser.parser=object();parser.image_parser=None
        parser._handle_url=lambda *args:('\n'.join(case['chunks']),None,False);parser._split_text=lambda *args:case['chunks']
        # Existing FastTokenizer reference is separately tested; inject actual token results here.
        parser.tokenizer=NS(tokenize_mixed=lambda text:['document','chunk'])
        message={'type':'file','file':{'file_data':'https://example.test/file.txt','filename':'file.txt','file_id':'f1'}}
        items=parser.parse_fine(message,info,user_context=context)
    case.update(message=message,info=info,expected=[projection(i) for i in items],calls=calls,embeddings=embeds)
Path('crates/poem-memory/tests/fixtures/media_fine_reference.json').write_text(json.dumps(dict(source_sha256=hashes,cases=cases),ensure_ascii=False,indent=2),encoding='utf-8')
