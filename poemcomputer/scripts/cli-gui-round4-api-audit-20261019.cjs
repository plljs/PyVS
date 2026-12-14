const fs=require('node:fs'),path=require('node:path'),vm=require('node:vm'),assert=require('node:assert/strict');
const root=path.resolve(__dirname,'..');const ts=require(path.join(root,'crates/poem-gui/ui/node_modules/typescript'));
const source=fs.readFileSync(path.join(root,'crates/poem-gui/ui/src/components/settings/ApiSettings.tsx'),'utf8');
const tree=ts.createSourceFile('ApiSettings.tsx',source,ts.ScriptTarget.Latest,true,ts.ScriptKind.TSX);
function declaration(name){let found;function visit(node){if((ts.isFunctionDeclaration(node)||ts.isVariableDeclaration(node))&&node.name?.getText(tree)===name)found=node;ts.forEachChild(node,visit);}visit(tree);assert(found,`production declaration ${name}`);return ts.isVariableDeclaration(found)?`const ${found.getText(tree)};`:found.getText(tree);}

const declarations=['loadProfiles','deactivateProfile','saveProfile'].map(declaration).join('\n');
let active=null,selected=null,editing=null,profiles=[],patch=null,calls=[],release=null,block=null;
const example=id=>({id,name:id,base_url:'https://fixture.invalid',provider:'openai',model:id,models:[id],api_key:'test',max_tokens:8192,model_settings:{}});
const out={};const code=ts.transpileModule(`function render(config:any,editingProfile:any,activeProfileId:any){${declarations};return {loadProfiles,deactivateProfile,saveProfile};} exports.render=render;`,{compilerOptions:{module:ts.ModuleKind.CommonJS,target:ts.ScriptTarget.ES2022}}).outputText;
vm.runInNewContext(code,{exports:out,console,setProfiles:value=>profiles=typeof value==='function'?value(profiles):value,setActiveProfileId:v=>active=v,setSelectedProfile:v=>selected=v,setEditingProfile:v=>editing=v,setProfileBusy(){},addToast(){},updateConfig:v=>patch=v,formatInvokeError:String,useConfigStore:{getState:()=>({loadConfig:async()=>{}})},invoke:async(command,args)=>{calls.push({command,args});if(command==='list_api_profiles')return [example('A')];if(command==='save_api_profile'){if(block)await block;return args.profile;}return {};}});
(async()=>{
 const results=[];
 await out.render({base_url:'other',provider:'other',model:'other'},null,null).loadProfiles();assert.equal(active,'A');results.push({id:'T05',observed:{actualConfig:'other',markedActive:active}});
 calls=[];patch=null;out.render({},example('A'),'A').deactivateProfile();assert.equal(calls.length,0);assert.equal(patch.api_key,'');results.push({id:'T06',observed:{persistCommands:calls.length,draftCleared:true}});
 block=new Promise(r=>release=r);const pending=out.render({},example('A'),null).saveProfile();selected='B';editing=example('B');release();await pending;assert.equal(selected,'A');assert.equal(editing.id,'A');results.push({id:'T07',observed:{selectedBeforeResponse:'B',selectedAfterResponse:selected}});
 console.log(JSON.stringify({boundary:'actual AST extracted component functions; mock IPC/setters; asserts current defects',results},null,2));
})().catch(e=>{console.error(e);process.exitCode=1});
