// Actual diagnostic handlers, mocked native calls and download APIs.
const fs=require('node:fs'),path=require('node:path'),vm=require('node:vm'),assert=require('node:assert/strict');
const ui=path.resolve(__dirname,'../crates/poem-gui/ui'),ts=require(path.join(ui,'node_modules/typescript'));
const file=path.join(ui,'src/components/plugins/PluginExecutionDiagnostics.tsx'),source=ts.createSourceFile(file,fs.readFileSync(file,'utf8'),ts.ScriptTarget.Latest,true,ts.ScriptKind.TSX),code={};
function visit(n){if(ts.isVariableDeclaration(n)&&['refresh','clear','download'].includes(n.name.getText(source))){const name=n.name.getText(source);code[name]=(name==='refresh'?n.initializer.arguments[0]:n.initializer).getText(source);}ts.forEachChild(n,visit);}visit(source);assert.equal(Object.keys(code).length,3);
function fixture(){let epoch=0,clicks=0;const jobs=[],busy=[],blobs=[];const ctx={exports:{},pluginId:'demo',workspace:'A',entries:[{id:'entry',method:'tools.call'}],token:'token',viewOwner:{epoch:0},errorOwner:{epoch:0},resetConfirm:true,busy:false,operation:{current:null},sequence:{current:0},context:{current:{capture:()=>({epoch})}},current:owner=>owner.epoch===epoch,
 setBusy:v=>busy.push(v),setError:()=>{},setErrorOwner:owner=>{ctx.errorOwner=owner;},setResetConfirm:()=>{},setViewOwner:owner=>{ctx.viewOwner=owner;},setEntries:entries=>{ctx.entries=entries;},setToken:token=>{ctx.token=token;},
 invoke:(command,args)=>new Promise((resolve,reject)=>jobs.push({command,args,resolve,reject})),Blob:class{constructor(parts){blobs.push(parts[0]);}},URL:{createObjectURL:()=>"blob:fixture",revokeObjectURL:()=>{}},document:{createElement:()=>({click:()=>{clicks++;}})},window:{setTimeout:fn=>fn()}};
 vm.createContext(ctx);for(const [name,value]of Object.entries(code))vm.runInContext(ts.transpileModule('exports.'+name+'='+value,{compilerOptions:{target:ts.ScriptTarget.ES2022,module:ts.ModuleKind.CommonJS}}).outputText,ctx);ctx.refresh=ctx.exports.refresh;return {ctx,jobs,busy,blobs,clicks:()=>clicks,change:()=>{epoch++;}};
}
const flush=()=>new Promise(resolve=>setImmediate(resolve));
(async()=>{
 const ok=fixture();ok.ctx.exports.download();assert.equal(ok.clicks(),1);assert.equal(JSON.parse(ok.blobs[0]).workspace,'A');ok.change();ok.ctx.exports.download();assert.equal(ok.clicks(),1,'old logs cannot be exported under a new context');await ok.ctx.exports.clear();assert.equal(ok.jobs.length,0);
 const f=fixture(),first=f.ctx.exports.clear(),duplicate=f.ctx.exports.clear();assert.equal(f.jobs.length,1);f.ctx.exports.download();assert.equal(f.clicks(),0,'clear must block exporting stale entries');f.jobs[0].resolve();await flush();f.jobs[1].resolve({entries:[],workspaceToken:'new'});await Promise.all([first,duplicate]);assert.equal(f.ctx.operation.current,null);assert.equal(f.busy.at(-1),false);
 const reset=fixture();reset.ctx.resetConfirm=false;await reset.ctx.exports.clear(true);assert.equal(reset.jobs.length,0,'global reset requires current explicit confirmation');
 const stale=fixture(),read=stale.ctx.exports.refresh();stale.change();stale.jobs[0].resolve({entries:[{id:'stale'}],workspaceToken:'stale'});await read;assert.equal(stale.ctx.entries[0].id,'entry');
 const replaced=fixture(),old=replaced.ctx.exports.clear();replaced.change();const newer={};replaced.ctx.operation.current=newer;replaced.jobs[0].resolve();await old;assert.equal(replaced.ctx.operation.current,newer);
 console.log('PASS: actual diagnostics handlers scope export/clear, reject duplicates and unconfirmed reset, retain replacement ownership and ignore stale reads. No native deletion/WebView verification.');
})().catch(error=>{console.error(error);process.exitCode=1;});
