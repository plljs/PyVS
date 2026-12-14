const fs=require('node:fs'),path=require('node:path'),vm=require('node:vm'),assert=require('node:assert/strict');
const root=path.resolve(__dirname,'..');const ts=require(path.join(root,'crates/poem-gui/ui/node_modules/typescript'));
const source=fs.readFileSync(path.join(root,'crates/poem-gui/ui/src/components/settings/ApiSettings.tsx'),'utf8');
const tree=ts.createSourceFile('ApiSettings.tsx',source,ts.ScriptTarget.Latest,true,ts.ScriptKind.TSX);
function declaration(name){let found;function visit(node){if((ts.isFunctionDeclaration(node)||ts.isVariableDeclaration(node))&&node.name?.getText(tree)===name)found=node;ts.forEachChild(node,visit);}visit(tree);assert(found,`production declaration ${name}`);return ts.isVariableDeclaration(found)?`const ${found.getText(tree)};`:found.getText(tree);}
const pure=['normalizeModelName','findModelsDevModel'].map(declaration).join('\n');
const inner=['updateProfile','updateModelSettings','autofillModelSettings'].map(declaration).join('\n');
let displayed={id:'A',provider:'openai',model:'model-A',model_settings:{}},selected='A',release;
const wait=new Promise(resolve=>release=resolve);const a=structuredClone(displayed);
const output={};const code=ts.transpileModule(`${pure}\nfunction render(editingProfile:any,editingModel:string){const editingModelSettings=editingProfile.model_settings?.[editingModel]||{};${inner};return {autofillModelSettings};} exports.render=render;`,{compilerOptions:{module:ts.ModuleKind.CommonJS,target:ts.ScriptTarget.ES2022}}).outputText;
vm.runInNewContext(code,{exports:output,console,Date,localStorage:{getItem:()=>null,setItem(){}},MODELS_DEV_CACHE_KEY:'fixture',MODELS_DEV_TTL_MS:1000,MODELS_DEV_URL:'https://example.invalid',setModelsDevLoading(){},setEditingProfile:value=>displayed=typeof value==='function'?value(displayed):value,fetch:async()=>{await wait;return {ok:true,json:async()=>({openai:{models:{'model-A':{name:'model-A',limit:{context:123456}}}}})}}});
(async()=>{
 const pending=output.render(a,'model-A').autofillModelSettings('model-A');
 selected='B';displayed={id:'B',provider:'openai',model:'model-B',model_settings:{}};
 release();await pending;
 assert.equal(selected,'B');assert.equal(displayed.id,'B');assert(!displayed.model_settings['model-A']);
 console.log(JSON.stringify({id:'S18',passed:true,boundary:'actual TS AST-extracted functions and React render closure semantics; mocked fetch and setters',evidence:{selectedProfile:selected,editingProfile:displayed.id,lateMetadataRestoredOldProfile:false}},null,2));
})().catch(error=>{console.error(error);process.exitCode=1;});
