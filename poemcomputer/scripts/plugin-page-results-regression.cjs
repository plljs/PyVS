const fs=require('node:fs'),path=require('node:path'),vm=require('node:vm'),assert=require('node:assert/strict');
const root=path.resolve(__dirname,'..'),ui=path.join(root,'crates/poem-gui/ui'),ts=require(path.join(ui,'node_modules/typescript'));
const m={exports:{}};vm.runInNewContext(ts.transpileModule(fs.readFileSync(path.join(ui,'src/utils/pluginPageResults.ts'),'utf8'),{compilerOptions:{module:ts.ModuleKind.CommonJS,target:ts.ScriptTarget.ES2022}}).outputText,{module:m,exports:m.exports});
const project=(method,result)=>JSON.parse(JSON.stringify(m.exports.publicPluginPageResult(method,result)));
const full={id:'slide',title:'Slide',html:'<p>saved body</p>'},summary={id:'slide',title:'Slide'};
for(const value of [full,summary]){
 assert.deepEqual(project('pages.create',value),summary);
 assert.deepEqual(project('pages.open',value),{id:'slide'});
 assert.deepEqual(project('pages.list',[value]),[summary]);
}
assert.deepEqual(project('pages.open',{id:'slide'}),{id:'slide'});
assert.equal(project('pages.remove',full),null);
assert.equal(full.html,'<p>saved body</p>','projection must not mutate trusted rendering input');
assert.throws(()=>project('pages.list',null));assert.throws(()=>project('pages.create',{id:'slide'}));
assert.throws(()=>project('pages.open',{id:1}));
const frame=fs.readFileSync(path.join(ui,'src/components/plugins/PluginFrame.tsx'),'utf8');
assert(frame.includes('result=publicPluginPageResult(data.method,result)'),'frame must project after applying page UI state');
console.log('PASS: native/workbench/chat page results share SDK metadata shapes without mutating renderer input; no actual WebView verification.');

if(process.argv.includes('--emit-contract'))console.log('PUBLIC_PAGE_CONTRACT '+JSON.stringify({native:{list:[full],create:full,open:full,remove:full},public:{list:project('pages.list',[full]),create:project('pages.create',full),open:project('pages.open',full),remove:project('pages.remove',full)}}));
