const fs=require('node:fs'),path=require('node:path'),vm=require('node:vm'),assert=require('node:assert/strict');
const root=path.resolve(__dirname,'..');const ts=require(path.join(root,'crates/poem-gui/ui/node_modules/typescript'));
const source=fs.readFileSync(path.join(root,'crates/poem-gui/ui/src/components/settings/ApiSettings.tsx'),'utf8');
const tree=ts.createSourceFile('ApiSettings.tsx',source,ts.ScriptTarget.Latest,true,ts.ScriptKind.TSX);
function declaration(name){let found;function visit(node){if((ts.isFunctionDeclaration(node)||ts.isVariableDeclaration(node))&&node.name?.getText(tree)===name)found=node;ts.forEachChild(node,visit);}visit(tree);assert(found,`production declaration ${name}`);return ts.isVariableDeclaration(found)?`const ${found.getText(tree)};`:found.getText(tree);}


const declarations=['loadProfiles','deleteProfile'].map(declaration).join('\n');let selected='A',editing={id:'A'},profiles=[{id:'A'},{id:'B'}],release,wait;const result={};
const code=ts.transpileModule(`function render(config:any,profiles:any,selectedProfile:any,activeProfileId:any){${declarations};return {loadProfiles,deleteProfile};}exports.render=render;`,{compilerOptions:{module:ts.ModuleKind.CommonJS,target:ts.ScriptTarget.ES2022}}).outputText;
vm.runInNewContext(code,{exports:result,console,profileReadRevision:{current:0},setProfiles:v=>profiles=typeof v==='function'?v(profiles):v,setSelectedProfile:v=>selected=typeof v==='function'?v(selected):v,setEditingProfile:v=>editing=typeof v==='function'?v(editing):v,setActiveProfileId(){},setProfileBusy(){},addToast(){},formatInvokeError:String,useConfigStore:{getState:()=>({settingsWorkspace:'A'})},invoke:async c=>{await wait;return c==='list_api_profiles'?[{id:'A'}]:undefined;}});
(async()=>{const results=[];
 wait=new Promise(r=>release=r);const load=result.render({},profiles,'A',null).loadProfiles();selected='B';editing={id:'B',name:'unsaved'};release();await load;assert.equal(editing.id,'B');assert.equal(editing.name,'unsaved');results.push({id:'U04',observed:{editingBefore:'B',editingAfter:editing.id}});
 profiles=[{id:'A'},{id:'B'}];wait=new Promise(r=>release=r);const del=result.render({},profiles,'A',null).deleteProfile('A');selected='B';editing={id:'B'};release();await del;assert.equal(editing.id,'B');assert.equal(selected,'B');results.push({id:'U05',observed:{selectedBefore:'B',selectedAfter:selected,editingAfter:editing}});
 console.log(JSON.stringify({boundary:'AST extracted actual API component functions, isolated IPC/setters; positive repair regressions',results},null,2));})().catch(e=>{console.error(e);process.exitCode=1});
