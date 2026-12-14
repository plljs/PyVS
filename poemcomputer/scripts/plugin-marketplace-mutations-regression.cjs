// Execute the actual component handler initializers with deferred native calls.
// This checks same-render admission/ownership; it is not a WebView test.
const fs=require('node:fs'),path=require('node:path'),vm=require('node:vm'),assert=require('node:assert/strict');
const ui=path.resolve(__dirname,'../crates/poem-gui/ui'),ts=require(path.join(ui,'node_modules/typescript'));
const file=path.join(ui,'src/components/common/PluginMarketplaceModal.tsx'),source=ts.createSourceFile(file,fs.readFileSync(file,'utf8'),ts.ScriptTarget.Latest,true,ts.ScriptKind.TSX);
const wanted=new Set(['selectLocal','manageLocal','removeComponent','handleToggle']),handlers={};
function visit(node){if(ts.isVariableDeclaration(node)&&wanted.has(node.name.getText(source)))handlers[node.name.getText(source)]=node.initializer.getText(source);ts.forEachChild(node,visit);}visit(source);
assert.equal(Object.keys(handlers).length,4);
function fixture(){
 let epoch=0,next=0;const pending=[],calls=[],busy=[],reports=[],toggleStates=[],toasts=[],refreshes=[];
 const ctx={exports:{},localBusy:false,localSource:' plugin.pvix ',localKind:'plugin',localComponentId:'demo',localTarget:'demo',localRequests:{current:new Map()},toggleRequests:{current:new Map()},
 crypto:{randomUUID:()=>String(++next)},workspaceScope:{current:{capture:()=>({epoch})}},isCurrentScope:token=>token.epoch===epoch,
 releaseOwnedPluginRequest:(map,key,id)=>{if(map.get(key)!==id)return false;map.delete(key);return true;},
 setLocalBusy:v=>busy.push(v),setLocalSource:()=>{},setLocalReport:v=>reports.push(v),setLocalTarget:()=>{},setSelected:()=>{},
 setTogglingIds:fn=>{toggleStates.push(fn(new Set()));},addToast:value=>toasts.push(value),t:key=>key,formatInvokeError:String,
 invoke:(method,args)=>{calls.push({method,args});return new Promise((resolve,reject)=>pending.push({resolve,reject}));},
 toggleExtension:item=>{calls.push({method:'toggle',item});return new Promise((resolve,reject)=>pending.push({resolve,reject}));},
 useConfigStore:{getState:()=>({loadConfig:async()=>{if(ctx.refreshError)throw ctx.refreshError;}})},loadInstalled:async()=>{refreshes.push(true);},window:{dispatchEvent:()=>{}},Event:class{},Map,Set};
 vm.createContext(ctx);
 for(const [name,initializer] of Object.entries(handlers)){const code=ts.transpileModule('exports.'+name+'='+initializer,{compilerOptions:{target:ts.ScriptTarget.ES2022,module:ts.ModuleKind.CommonJS}}).outputText;vm.runInContext(code,ctx);}
 return {ctx,pending,calls,busy,reports,toggleStates,toasts,refreshes,changeScope:()=>{epoch++;ctx.localRequests.current.clear();ctx.toggleRequests.current.clear();}};
}
(async()=>{
 for(const name of ['selectLocal','manageLocal','removeComponent']){
  const f=fixture(),arg=name==='selectLocal'?false:name==='manageLocal'?'install':{kind:'skill',id:'demo'};
  const first=f.ctx.exports[name](arg),second=f.ctx.exports[name](arg);assert.equal(f.calls.length,1,name+' must reserve synchronously before React state changes');
  f.pending[0].resolve(name==='selectLocal'?'selected.pvix':'done');await Promise.all([first,second]);assert.equal(f.ctx.localRequests.current.size,0);assert.equal(f.busy.at(-1),false);
 }
 const f=fixture();const old=f.ctx.exports.manageLocal('install');f.changeScope();const newer=f.ctx.exports.removeComponent({kind:'skill',id:'new'});const owner=f.ctx.localRequests.current.get('local');
 f.pending[0].resolve('old');await old;assert.equal(f.ctx.localRequests.current.get('local'),owner,'old finally must not release replacement');assert.equal(f.busy.includes(false),false);
 f.pending[1].resolve('new');await newer;assert.equal(f.ctx.localRequests.current.size,0);assert.equal(f.busy.at(-1),false);
 const g=fixture(),item={kind:'plugin',id:'demo',runtimeId:'demo',toggleSupported:true,enabled:true,name:'Demo'};
 const first=g.ctx.exports.handleToggle(item),duplicate=g.ctx.exports.handleToggle(item);assert.equal(g.calls.length,1);g.pending[0].resolve();await Promise.all([first,duplicate]);assert.equal(g.ctx.toggleRequests.current.size,0);
 const refreshed=fixture();refreshed.ctx.refreshError=new Error('config refresh failed');const committed=refreshed.ctx.exports.handleToggle(item);refreshed.pending[0].resolve();await committed;
 assert(refreshed.toasts.some(t=>t.type==='info'&&t.message==='plugins.marketplace.committedRefreshFailed'));assert(refreshed.toasts.some(t=>t.type==='success'));assert(!refreshed.toasts.some(t=>t.message==='plugins.marketplace.toggleFailed'));assert.equal(refreshed.refreshes.length,1,'catalog refresh continues after configuration refresh failure');assert.equal(refreshed.ctx.toggleRequests.current.size,0);
 const h=fixture(),failed=h.ctx.exports.manageLocal('install');h.pending[0].reject(new Error('native failure'));await failed;assert.equal(h.ctx.localRequests.current.size,0);assert.equal(h.busy.at(-1),false);
 console.log('PASS: actual local-select/install/remove/toggle handlers reject same-render duplicates, preserve replacement ownership and release failed requests; no actual WebView verification.');
})().catch(error=>{console.error(error);process.exitCode=1;});
