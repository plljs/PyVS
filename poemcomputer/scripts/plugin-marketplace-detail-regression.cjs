// Execute the real detail effect with deferred responses; no actual WebView.
const fs=require('node:fs'),path=require('node:path'),vm=require('node:vm'),assert=require('node:assert/strict');
const ui=path.resolve(__dirname,'../crates/poem-gui/ui'),ts=require(path.join(ui,'node_modules/typescript'));
const file=path.join(ui,'src/components/common/PluginMarketplaceModal.tsx'),source=ts.createSourceFile(file,fs.readFileSync(file,'utf8'),ts.ScriptTarget.Latest,true,ts.ScriptKind.TSX);
let effect;function visit(n){if(ts.isCallExpression(n)&&n.expression.getText(source)==='useEffect'&&n.arguments[0]?.getText(source).includes("'get_marketplace_plugin'"))effect=n.arguments[0].getText(source);ts.forEachChild(n,visit);}visit(source);assert(effect);
function fixture(){const pending=new Map(),state={};const ctx={exports:{},formatInvokeError:String,selected:{source:'marketplace',item:{id:'demo'}},detailContext:'context-a',detailContextRef:{current:'context-a'},config:{language:'en'},workspaceScope:{current:{capture:()=>({})}},isCurrentScope:()=>true,
 invoke:method=>new Promise((resolve,reject)=>pending.set(method,{resolve,reject})),setSelected:fn=>{ctx.selected=fn(ctx.selected);}};
 for(const key of ['SelectedDetail','SelectedVersions','SelectedRatings','SelectedComments','DetailLoading','MarketplaceError','LoadedDetailContext','SettledDetailContext'])ctx['set'+key]=value=>{state[key]=value;};
 const context=vm.createContext(ctx);vm.runInContext(ts.transpileModule('exports.effect='+effect,{compilerOptions:{target:ts.ScriptTarget.ES2022,module:ts.ModuleKind.CommonJS}}).outputText,context);const cleanup=ctx.exports.effect();
 return {ctx,state,cleanup,finish:id=>{for(const [method,request]of pending)request.resolve(method==='get_marketplace_plugin'?{id,name:'Demo'}:[]);}};}
const flush=()=>new Promise(resolve=>setImmediate(resolve));
(async()=>{
 const ok=fixture();ok.finish('demo');await flush();assert.equal(ok.state.SelectedDetail.id,'demo');assert.equal(ok.state.LoadedDetailContext,'context-a');assert.equal(ok.state.SettledDetailContext,'context-a');assert.equal(ok.state.DetailLoading,false);
 const stale=fixture();stale.ctx.detailContextRef.current='context-b';stale.finish('demo');await flush();assert.equal(stale.state.SelectedDetail,null);assert.equal(stale.state.LoadedDetailContext,null);assert.equal(stale.state.SettledDetailContext,undefined);
 const mismatch=fixture();mismatch.finish('other-plugin');await flush();assert.equal(mismatch.state.SelectedDetail,null);assert(mismatch.state.MarketplaceError.includes('identity'));assert.equal(mismatch.state.DetailLoading,false);assert.equal(mismatch.state.SettledDetailContext,'context-a','failed details must not leave a permanent loading state');
 const closed=fixture();closed.cleanup();closed.finish('demo');await flush();assert.equal(closed.state.SelectedDetail,null);
 console.log('PASS: actual marketplace detail effect scopes response groups, refuses mismatched plugin IDs, releases failed loading state and ignores detached results; no actual WebView verification.');
})().catch(error=>{console.error(error);process.exitCode=1;});
