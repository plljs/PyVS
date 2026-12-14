// Actual settings handlers with deferred host calls; no React/WebView execution.
const fs=require('node:fs'),path=require('node:path'),vm=require('node:vm'),assert=require('node:assert/strict');
const ui=path.resolve(__dirname,'../crates/poem-gui/ui'),ts=require(path.join(ui,'node_modules/typescript'));
const file=path.join(ui,'src/components/settings/PluginsSettings.tsx'),source=ts.createSourceFile(file,fs.readFileSync(file,'utf8'),ts.ScriptTarget.Latest,true,ts.ScriptKind.TSX);
const code={};function visit(n){if(ts.isVariableDeclaration(n)&&['mutate','refresh'].includes(n.name.getText(source))){const name=n.name.getText(source);code[name]=(name==='refresh'?n.initializer.arguments[0]:n.initializer).getText(source);}ts.forEachChild(n,visit);}visit(source);assert(code.mutate&&code.refresh);
function fixture(){let epoch=0,next=0;const jobs=[],toasts=[],pending=[],items=[],diagnostics=[];let refreshes=0;
 const ctx={exports:{},pendingRequest:{current:null},pending:null,loading:false,catalogCurrent:true,catalogOwner:{epoch:0},workspace:'A',generation:{current:0},crypto:{randomUUID:()=>String(++next)},workspaceScope:{current:{capture:()=>({epoch})}},isCurrentScope:token=>token.epoch===epoch,
 setPending:v=>pending.push(v),setLoading:()=>{},setCatalogOwner:()=>{},setItems:v=>items.push(v),setDiagnostics:v=>diagnostics.push(v),t:key=>key,formatInvokeError:String,
 toggleExtension:()=>new Promise((resolve,reject)=>jobs.push({resolve,reject})),invoke:()=>new Promise((resolve,reject)=>jobs.push({resolve,reject})),loadPluginCatalog:()=>new Promise((resolve,reject)=>jobs.push({resolve,reject})),
 useConfigStore:{getState:()=>({loadConfig:async()=>{if(ctx.configError)throw ctx.configError;}})},useUIStore:{getState:()=>({addToast:value=>toasts.push(value)})},refresh:async()=>{refreshes++;},window:{dispatchEvent:()=>{}},Event:class{}};
 vm.createContext(ctx);for(const [name,value]of Object.entries(code))vm.runInContext(ts.transpileModule('exports.'+name+'='+value,{compilerOptions:{target:ts.ScriptTarget.ES2022,module:ts.ModuleKind.CommonJS}}).outputText,ctx);
 return {ctx,jobs,toasts,pending,items,diagnostics,refreshes:()=>refreshes,change:()=>{epoch++;ctx.pendingRequest.current=null;}};
}
(async()=>{
 const item={kind:'plugin',id:'demo',runtimeId:'demo',name:'Demo'};
 for(const connect of [false,true]){const f=fixture(),first=f.ctx.exports.mutate(item,connect),second=f.ctx.exports.mutate(item,connect);assert.equal(f.jobs.length,1);f.jobs[0].resolve();await Promise.all([first,second]);assert.equal(f.ctx.pendingRequest.current,null);assert.equal(f.refreshes(),1);}
 const f=fixture(),old=f.ctx.exports.mutate(item,false);f.change();await f.ctx.exports.mutate(item,false);assert.equal(f.jobs.length,1,'stale catalog owner must not target a new workspace');f.ctx.catalogOwner=f.ctx.workspaceScope.current.capture();const newer=f.ctx.exports.mutate(item,false),owner=f.ctx.pendingRequest.current;f.jobs[0].resolve();await old;assert.equal(f.ctx.pendingRequest.current,owner);assert.equal(f.toasts.length,0);f.jobs[1].resolve();await newer;assert.equal(f.ctx.pendingRequest.current,null);
 const g=fixture();g.ctx.configError=new Error('refresh failed');const committed=g.ctx.exports.mutate(item,false);g.jobs[0].resolve();await committed;assert(g.toasts.some(t=>t.type==='info'));assert(!g.toasts.some(t=>t.type==='error'));assert.equal(g.refreshes(),1);
 const h=fixture(),read=h.ctx.exports.refresh();h.change();h.jobs[0].resolve({items:[item],diagnostics:[]});await read;assert.equal(h.items.length,0);
 const bad=fixture(),failed=bad.ctx.exports.refresh();bad.jobs[0].reject(new Error('catalog failure'));await failed;assert.equal(bad.items[0].length,0);assert.equal(bad.diagnostics.length,1);
 console.log('PASS: actual settings toggle/MCP handlers reject same-render/stale-owner requests, preserve replacement ownership, separate refresh failure and reject stale catalogs. No actual WebView verification.');
})().catch(error=>{console.error(error);process.exitCode=1;});
