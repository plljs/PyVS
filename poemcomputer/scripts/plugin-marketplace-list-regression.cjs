// Actual debounced list effect, deferred mocked network calls; no WebView.
const fs=require('node:fs'),path=require('node:path'),vm=require('node:vm'),assert=require('node:assert/strict');
const ui=path.resolve(__dirname,'../crates/poem-gui/ui'),ts=require(path.join(ui,'node_modules/typescript'));
const file=path.join(ui,'src/components/common/PluginMarketplaceModal.tsx'),source=ts.createSourceFile(file,fs.readFileSync(file,'utf8'),ts.ScriptTarget.Latest,true,ts.ScriptKind.TSX);
let effect;function visit(n){if(ts.isCallExpression(n)&&n.expression.getText(source)==='useEffect'&&n.arguments[0]?.getText(source).includes("'list_marketplace_plugins'"))effect=n.arguments[0].getText(source);ts.forEachChild(n,visit);}visit(source);assert(effect);
function fixture(){let timer,request;const state={};const ctx={exports:{},tab:'marketplace',marketplaceConfig:{configured:true},marketplaceListContext:'query-a',marketplaceListContextRef:{current:'query-a'},workspaceScope:{current:{capture:()=>({})}},isCurrentScope:()=>true,query:'alpha',kind:'all',feature:'all',sortMode:'relevance',marketplacePage:1,config:{language:'en'},formatInvokeError:String,
 window:{setTimeout:fn=>{timer=fn;return 1;},clearTimeout:()=>{}},invoke:()=>new Promise((resolve,reject)=>{request={resolve,reject};}),setSelected:()=>{}};
 for(const key of ['MarketplaceLoading','MarketplaceError','MarketplaceItems','MarketplacePagination','LoadedMarketplaceListContext','SettledMarketplaceListContext'])ctx['set'+key]=value=>{state[key]=value;};
 vm.createContext(ctx);vm.runInContext(ts.transpileModule('exports.effect='+effect,{compilerOptions:{target:ts.ScriptTarget.ES2022,module:ts.ModuleKind.CommonJS}}).outputText,ctx);const cleanup=ctx.exports.effect();timer();
 return {ctx,state,cleanup,resolve:()=>request.resolve({items:[{id:'demo'}],pagination:{page:1,total:1,total_pages:1}}),reject:()=>request.reject(new Error('request failed'))};}
const flush=()=>new Promise(resolve=>setImmediate(resolve));
(async()=>{
 const ok=fixture();ok.resolve();await flush();assert.equal(ok.state.MarketplaceItems[0].id,'demo');assert.equal(ok.state.LoadedMarketplaceListContext,'query-a');assert.equal(ok.state.MarketplaceLoading,false);
 const stale=fixture();stale.ctx.marketplaceListContextRef.current='query-b';stale.resolve();await flush();assert.equal(stale.state.MarketplaceItems,undefined);assert.equal(stale.state.SettledMarketplaceListContext,undefined);
 const failure=fixture();failure.reject();await flush();assert.equal(failure.state.MarketplaceLoading,false);assert.equal(failure.state.SettledMarketplaceListContext,'query-a');assert(failure.state.MarketplaceError.includes('failed'));
 const detached=fixture();detached.cleanup();detached.resolve();await flush();assert.equal(detached.state.MarketplaceItems,undefined);
 const text=fs.readFileSync(file,'utf8');assert(text.includes('visibleMarketplace = listVisible?marketplaceItems:[]'));assert(text.includes('installing || detailLoading'));
 console.log('PASS: actual list effect rejects stale query/detached results, settles failures and scopes visible cards/pagination; detail installation waits for loading. No actual WebView verification.');
})().catch(error=>{console.error(error);process.exitCode=1;});
