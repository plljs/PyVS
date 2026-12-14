const fs=require('node:fs'),path=require('node:path'),vm=require('node:vm'),assert=require('node:assert/strict');
const root=path.resolve(__dirname,'..');const ts=require(path.join(root,'crates/poem-gui/ui/node_modules/typescript'));
const source=fs.readFileSync(path.join(root,'crates/poem-gui/ui/src/components/settings/GeneralSettings.tsx'),'utf8');
const tree=ts.createSourceFile('ApiSettings.tsx',source,ts.ScriptTarget.Latest,true,ts.ScriptKind.TSX);
function declaration(name){let found;function visit(node){if((ts.isFunctionDeclaration(node)||ts.isVariableDeclaration(node))&&node.name?.getText(tree)===name)found=node;ts.forEachChild(node,visit);}visit(tree);assert(found,`production declaration ${name}`);return ts.isVariableDeclaration(found)?`const ${found.getText(tree)};`:found.getText(tree);}



let workspace='A',release,loads=0;const wait=new Promise(r=>release=r),writes=[],out={};const code=ts.transpileModule(`${declaration('migrateCache')} exports.run=migrateCache;`,{compilerOptions:{module:ts.ModuleKind.CommonJS,target:ts.ScriptTarget.ES2022}}).outputText;
vm.runInNewContext(code,{exports:out,workspace:'A',cacheDirectory:'new-cache',cleanWorkspacePath:v=>v,setMigratingCache(){},setStorageRefresh(){},addToast(){},formatInvokeError:String,useConfigStore:{getState:()=>({loadConfig:async()=>{loads++;},config:{working_directory:workspace,runtime_preferences:{}},saveConfigPatch:async patch=>writes.push({workspace,patch})})},invoke:async()=>{await wait;}});
(async()=>{const running=out.run();workspace='B';release();await running;assert.equal(writes.length,0);assert.equal(loads,1);console.log(JSON.stringify({id:'U06',boundary:'actual AST extracted migration handler; mocked migration and store',observed:{migrated:'A',settingsWritten:null,authoritativeReload:true}},null,2));})().catch(e=>{console.error(e);process.exitCode=1});
