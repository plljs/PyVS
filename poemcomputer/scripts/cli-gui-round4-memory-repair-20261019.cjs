const fs=require('node:fs'),path=require('node:path'),vm=require('node:vm'),assert=require('node:assert/strict');
const root=path.resolve(__dirname,'..');const ts=require(path.join(root,'crates/poem-gui/ui/node_modules/typescript'));
const source=fs.readFileSync(path.join(root,'crates/poem-gui/ui/src/components/settings/MemorySettings.tsx'),'utf8');
const tree=ts.createSourceFile('ApiSettings.tsx',source,ts.ScriptTarget.Latest,true,ts.ScriptKind.TSX);
function declaration(name){let found;function visit(node){if((ts.isFunctionDeclaration(node)||ts.isVariableDeclaration(node))&&node.name?.getText(tree)===name)found=node;ts.forEachChild(node,visit);}visit(tree);assert(found,`production declaration ${name}`);return ts.isVariableDeclaration(found)?`const ${found.getText(tree)};`:found.getText(tree);}


let workspace='A',release;const wait=new Promise(r=>release=r),writes=[];
const out={};const code=ts.transpileModule(`${declaration('confirm')} exports.confirm=confirm;`,{compilerOptions:{module:ts.ModuleKind.CommonJS,target:ts.ScriptTarget.ES2022}}).outputText;
vm.runInNewContext(code,{exports:out,pending:'memos',migrate:true,config:{working_directory:'A'},console,setProgress(){},setMessage(){},invoke:async()=>{await wait;return 1;},useConfigStore:{getState:()=>({settingsWorkspace:workspace,saveConfigPatch:async (patch,target)=>writes.push({workspace:target||workspace,patch})})}});
(async()=>{const pending=out.confirm();workspace='B';release();await pending;assert.equal(writes[0].workspace,'A');console.log(JSON.stringify({id:'T09',boundary:'actual AST-extracted MemorySettings confirm; isolated IPC/store seam',observed:{checkedWorkspace:'A',writtenWorkspace:writes[0].workspace}},null,2));})().catch(e=>{console.error(e);process.exitCode=1});
