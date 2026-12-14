const fs=require('node:fs'),path=require('node:path'),vm=require('node:vm'),assert=require('node:assert/strict');
const root=path.resolve(__dirname,'..');const ts=require(path.join(root,'crates/poem-gui/ui/node_modules/typescript'));
const source=fs.readFileSync(path.join(root,'crates/poem-gui/ui/src/components/settings/PromptTemplatesSettings.tsx'),'utf8');
const tree=ts.createSourceFile('ApiSettings.tsx',source,ts.ScriptTarget.Latest,true,ts.ScriptKind.TSX);
function declaration(name){let found;function visit(node){if((ts.isFunctionDeclaration(node)||ts.isVariableDeclaration(node))&&node.name?.getText(tree)===name)found=node;ts.forEachChild(node,visit);}visit(tree);assert(found,`production declaration ${name}`);return ts.isVariableDeclaration(found)?`const ${found.getText(tree)};`:found.getText(tree);}



const output={};const declarations=['allCategory','[filter, setFilter]','categories','filtered'].map(declaration).join('\n');
let initialized=false,state;
const code=ts.transpileModule(`function render(t:any,templates:any){${declarations};return {filtered,categories};} exports.render=render;`,{compilerOptions:{module:ts.ModuleKind.CommonJS,target:ts.ScriptTarget.ES2022}}).outputText;
vm.runInNewContext(code,{exports:output,useState:initial=>{if(!initialized){state=initial;initialized=true;}return [state,value=>state=value];}});
const templates=[{id:'a',category:'coding'}];assert.equal(output.render(()=> '全部',templates).filtered.length,1);assert.equal(output.render(()=> 'All',templates).filtered.length,1);
console.log(JSON.stringify({id:'U08',passed:true,boundary:'actual AST extracted filter state and expressions across retained renders',visibleAfterLanguageChange:1}));
