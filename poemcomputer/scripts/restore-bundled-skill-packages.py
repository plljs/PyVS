"""Restore explicitly supplied archives as packages; never execute archive contents."""
import datetime,hashlib,json,shutil,stat,zipfile,posixpath
from pathlib import Path,PurePosixPath
ROOT=Path(__file__).resolve().parents[1];RES=ROOT/'crates/poem-gui/resources';DOWNLOADS=Path('C:/Users/ljs/Downloads')
SPECS=[('solidworks-automation','solidworks-automation-skill-main.zip','SolidWorks automation', ['solidworks-automation']),('gsap-skills','gsap-skills-main.zip','GSAP animation skills',[]),('animation-skills','skills-main.zip','UI and mobile animation skills',[]),('personal-homepage','personal-homepage-skill-main.zip','Personal homepage design',[]),('diagram-design','diagram-design-main.zip','Diagram design',[]),('archify','archify-main.zip','Architecture and website design',[]),('video-shotcraft','video-shotcraft-main.zip','Video shotcraft',[]),('jianying-editor','jianying-editor-skill-main.zip','Jianying video editing',[]),('ppt-studio','ppt-studio-main (1).zip','PPT studio',[])]
def within(path):path.resolve().relative_to(ROOT.resolve());return path
stamp=datetime.datetime.now().strftime('%Y%m%d-%H%M%S');stage=within(ROOT/'artifacts'/('bundled-skill-stage-'+stamp));stage.mkdir(parents=True)
packages=[]
for ident,archive,title,servers in SPECS:
 source=DOWNLOADS/archive;destination=stage/ident;destination.mkdir()
 with zipfile.ZipFile(source) as z:
  files=[i for i in z.infolist() if not i.is_dir()];roots={PurePosixPath(i.filename).parts[0] for i in files};assert len(roots)==1,archive
  prefix=next(iter(roots));total=0
  def contents(info, seen=None):
   seen=set() if seen is None else seen
   assert info.filename not in seen, 'symlink cycle'
   seen.add(info.filename)
   if not stat.S_ISLNK(info.external_attr>>16):return z.read(info)
   link=z.read(info).decode('utf-8');assert not link.startswith('/') and '\\' not in link
   resolved=posixpath.normpath(posixpath.join(posixpath.dirname(info.filename),link))
   assert resolved.startswith(prefix+'/') and '..' not in PurePosixPath(resolved).parts, 'external symlink'
   if resolved+'/' in z.namelist():return None
   return contents(z.getinfo(resolved),seen)
  for info in files:
   rel=PurePosixPath(info.filename);assert not rel.is_absolute() and '..' not in rel.parts and '\\' not in info.filename and all(':' not in part for part in rel.parts),info.filename
   assert not info.flag_bits & 1,'encrypted archive not supported'
   total+=info.file_size;assert total<512*1024*1024,'archive exceeds extraction budget'
   target=destination.joinpath(*rel.parts[1:]);target.resolve().relative_to(destination.resolve());target.parent.mkdir(parents=True,exist_ok=True)
   data=contents(info)
   if data is not None:target.write_bytes(data)
  for info in files:
   if stat.S_ISLNK(info.external_attr>>16) and contents(info) is None:
    target=destination.joinpath(*PurePosixPath(info.filename).parts[1:])
    source_path=(target.parent/z.read(info).decode('utf-8')).resolve();source_path.relative_to(destination.resolve())
    shutil.copytree(source_path,target)
  original=[str(p.relative_to(destination)).replace('\\','/') for p in destination.rglob('SKILL.md')]
  if not (destination/'SKILL.md').exists():
   entries=original
   if ident=='archify':entries=['archify/SKILL.md']
   links='\n'.join(f'- [{path}]({path})' for path in entries)
   (destination/'SKILL.md').write_text(f'---\nname: {ident}\ndescription: {title}. Package containing '+', '.join(Path(v).parent.name for v in entries)+f'.\n---\n\n# {title}\n\nThis is one installed skill package. Keep its directory structure and relative resources intact. Read the appropriate component guide before working on that topic; supporting guides are not independently installed skills. Resolve scripts and reference paths relative to the selected component guide.\n\n{links}\n',encoding='utf-8')
  # A root skill owns its nested subskills; original files remain byte-for-byte intact.
  for info in files:
   target=destination.joinpath(*PurePosixPath(info.filename).parts[1:])
   if contents(info) is None:continue
   assert hashlib.sha256(target.read_bytes()).digest()==hashlib.sha256(contents(info)).digest()
 packages.append({'id':ident,'name':title,'archive':archive,'sha256':hashlib.sha256(source.read_bytes()).hexdigest(),'skillRoots':[f'skills/{ident}'],'mcpServers':servers,'originalSkillFiles':original})
old=within(RES/'skills');backup=within(ROOT/'artifacts'/'backups'/('flat-bundled-skills-'+stamp));backup.parent.mkdir(parents=True,exist_ok=True)
# Preserve the product's two first-party workflows, separately from imported packages.
for ident in ['ppt_generate','template_ingest']:
 if (old/ident).is_dir():shutil.copytree(old/ident,stage/ident)
if old.exists():old.rename(backup)
stage.rename(old)
for ident,archive,title in [('drawio','drawio-mcp-main.zip','Draw.io MCP'),('cad-mcp','CAD-MCP-main.zip','CAD MCP'),('kicad','KiCAD-MCP-Server-main.zip','KiCad MCP'),('blender','mcp-for-blender-main.zip','Blender MCP')]:
 source=DOWNLOADS/archive;packages.append({'id':ident,'name':title,'archive':archive,'sha256':hashlib.sha256(source.read_bytes()).hexdigest(),'skillRoots':[],'mcpServers':[ident]})
index={'version':1,'packages':packages,'productSkills':['ppt_generate','template_ingest'],'excluded':[{'archive':'kicad.zip','reason':'MZ executable, not a ZIP archive; existing installed KiCad runtime is retained'}]}
(RES/'bundled-plugins.json').write_text(json.dumps(index,ensure_ascii=False,indent=2)+'\n',encoding='utf-8')
report={'backup':str(backup),'archivePackages':len(packages),'skillPackages':len(SPECS),'topLevelSkillDirectories':len(list(old.iterdir())),'index':str(RES/'bundled-plugins.json')}
(ROOT/'artifacts/bundled-skill-restore-20261008.json').write_text(json.dumps(report,ensure_ascii=False,indent=2),encoding='utf-8');print(json.dumps(report,ensure_ascii=False,indent=2))
