// Actual policy UI run/load/save functions; mocked native command only.
const fs=require('node:fs'),path=require('node:path'),vm=require('node:vm'),assert=require('node:assert/strict');
const ui=path.resolve(__dirname,'../crates/poem-gui/ui'),ts=require(path.join(ui,'node_modules/typescript'));
const file=path.join(ui,'src/components/plugins/PluginSourcePolicy.tsx'),source=ts.createSourceFile(file,fs.readFileSync(file,'utf8'),ts.ScriptTarget.Latest,true,ts.ScriptKind.TSX),code={};
function visit(n){if(ts.isVariableDeclaration(n)&&['run','load','save'].includes(n.name.getText(source)))code[n.name.getText(source)]=n.initializer.getText(source);ts.forEachChild(n,visit);}visit(source);assert.equal(Object.keys(code).length,3);
function fixture(){const jobs=[],snapshots=[],busy=[],messages=[];const ctx={exports:{},operation:{current:null},mounted:{current:true},snapshot:{revision:'r'},text:'{"version":1,"keys":{},"revokedKeys":[],"revokedPackages":[],"revokedSources":[]}',repair:false,empty:{version:1},setBusy:v=>busy.push(v),setMessage:v=>messages.push(v),setSnapshot:v=>snapshots.push(v),setText:()=>{},setRepair:()=>{},invoke:(command,args)=>new Promise((resolve,reject)=>jobs.push({command,args,resolve,reject}))};
 ctx.t=key=>key;vm.createContext(ctx);for(const [name,value]of Object.entries(code))vm.runInContext(ts.transpileModule('exports.'+name+'='+value,{compilerOptions:{target:ts.ScriptTarget.ES2022,module:ts.ModuleKind.CommonJS}}).outputText,ctx);ctx.run=ctx.exports.run;return {ctx,jobs,snapshots,busy,messages};}
(async()=>{
 const f=fixture(),first=f.ctx.exports.save(),duplicate=f.ctx.exports.save();assert.equal(f.jobs.length,1);f.jobs[0].resolve({revision:'new',policy:{version:1}});await Promise.all([first,duplicate]);assert.equal(f.snapshots.length,1);assert.equal(f.busy.at(-1),false);
 const closed=fixture(),pending=closed.ctx.exports.load();closed.ctx.mounted.current=false;closed.ctx.operation.current=null;closed.jobs[0].resolve({revision:'old',policy:{}});await pending;assert.equal(closed.snapshots.length,0);assert.equal(closed.busy.includes(false),false);
 const invalid=fixture();invalid.ctx.text='{';await invalid.ctx.exports.save();assert.equal(invalid.jobs.length,0);assert.equal(invalid.ctx.operation.current,null);assert(invalid.messages.at(-1));
 console.log('PASS: actual source-policy handlers reject duplicate save, drop disposed results and release invalid JSON requests. No native policy save/WebView verification.');
})().catch(error=>{console.error(error);process.exitCode=1;});
