"""Execute upstream skill file writer and ZIP parser unchanged against real temporary files."""
import ast,hashlib,json,tempfile,zipfile,re,shutil
from pathlib import Path
from types import SimpleNamespace
root=Path(r'C:\Users\ljs\Downloads\MemOS-main\src\memos\mem_reader\read_skill_memory')
ns=dict(Path=Path,zipfile=zipfile,re=re,shutil=shutil,timed=lambda f:f,
 logger=SimpleNamespace(info=lambda *a:None,warning=lambda *a:None),_TEXT_MAX_LEN=20)
hashes={}
for filename,names in [('process_skill_memory.py',{'_write_skills_to_file'}),('upload_skill_memory.py',{'_truncate','_extract_and_parse_skill_zip'})]:
 text=(root/filename).read_text(encoding='utf-8');hashes[filename]=hashlib.sha256(text.encode()).hexdigest()
 nodes=[n for n in ast.parse(text).body if isinstance(n,ast.FunctionDef) and n.name in names]
 tree=ast.Module(body=[ast.ImportFrom(module='__future__',names=[ast.alias(name='annotations')],level=0)]+nodes,type_ignores=[])
 exec(compile(ast.fix_missing_locations(tree),'unchanged-upstream','exec'),ns)
cases=[dict(name='full',skill=dict(name='My Skill',description='A detailed skill description remains untruncated.',trigger='A trigger containing more than twenty characters',procedure='one two three four five six seven',experience=['first experience that is very long','second'],preference=['prefer a long and precise answer'],examples=['example text'],scripts={'run':'print("hello")\n'},tool='invoke the tool carefully and completely',others={'detail':'inline lost by original any-heading parser','guide.md':'A reference document that is very long'})),dict(name='minimal',skill={'name':'空白 技能','description':'中文描述'}),dict(name='whitespace',skill={'name':'Whitespace','procedure':' \n ','experience':[],'others':{}})]
for case in cases:
 with tempfile.TemporaryDirectory() as temp:
  path=Path(ns['_write_skills_to_file'](case['skill'],{'user_id':'user'},dict(skills_local_tmp_dir=temp)))
  with zipfile.ZipFile(path) as archive:case['files']={name.split('/',1)[1]:archive.read(name).decode('utf-8').replace('\r\n','\n') for name in archive.namelist()}
  case['normalized_name']=path.stem;case['parsed']=ns['_extract_and_parse_skill_zip'](path)
Path('crates/poem-memory/tests/fixtures/skill_archive_reference.json').write_text(json.dumps(dict(source_sha256=hashes,cases=cases),ensure_ascii=False,indent=2),encoding='utf-8')
