const fs=require('node:fs'),path=require('node:path'),vm=require('node:vm'),assert=require('node:assert/strict');
const ui=path.resolve(__dirname,'../crates/poem-gui/ui'),ts=require(path.join(ui,'node_modules/typescript'));
function load(file,deps={}){deps={'../../i18n':{localizedLabels:value=>value,translateCurrent:key=>key,useI18n:()=>({t:key=>key})},...deps};const m={exports:{}};vm.runInNewContext(ts.transpileModule(fs.readFileSync(path.join(ui,file),'utf8'),{compilerOptions:{module:ts.ModuleKind.CommonJS,jsx:ts.JsxEmit.ReactJSX,target:ts.ScriptTarget.ES2022}}).outputText,{module:m,exports:m.exports,require:name=>deps[name]||{}});return m.exports;}
const sessionMerge=load('src/utils/pluginSession.ts');const persisted=[{id:'user',role:'user',content:'question'},{id:'assistant',content:'old chunk'}],live=[{id:'assistant',content:'latest streamed chunk'}];const merged=sessionMerge.mergePluginMessages(persisted,live);assert.equal(merged.length,2);assert.equal(merged[0].content,'question');assert.equal(merged[1].content,'latest streamed chunk');
const navigation=load('src/utils/pluginNavigation.ts');
const good={id:'poemppt',name:'PoemPPT',enabled:true,status:'enabled',ui:{route:'PoemPPT',title:'PoemPPT',navigation:'product-rail'}};
assert.deepEqual(Array.from(navigation.pagePlugins([good,{...good,id:'disabled',enabled:false},{...good,id:'invalid',status:'invalid'},{...good,id:'no-route',ui:{}}])).map(item=>item.id),['poemppt']);
const el=(type,props)=>({type,props});
const rail=load('src/components/layout/ProductRail.tsx',{'react/jsx-runtime':{jsx:el,jsxs:el},'lucide-react':new Proxy({},{get:(_,name)=>name}),'../../stores/useConfigStore':{useConfigStore:()=>({config:{theme:'light'}})},'../../stores/useUIStore':{useUIStore:()=>({openSettings(){}})},'../common/PluginIcon':{PluginIcon:'plugin-icon'}});
let selected;
const tree=rail.ProductRail({activeProduct:'PoemCode',activePlugin:'poemppt',plugins:[good],onSelect(){},onPluginSelect:item=>{selected=item.id;}});
function find(node,test){if(!node||typeof node!=='object')return;if(test(node))return node;for(const child of [node.props?.children].flat(Infinity)){const result=find(child,test);if(result)return result;}}
const button=find(tree,node=>node.type==='button'&&node.props.title==='PoemPPT');assert(button);assert.equal(button.props['aria-current'],'page');button.props.onClick();assert.equal(selected,'poemppt');
assert.equal(find(tree,node=>node.props?.title?.startsWith('PoemCode')).props['aria-current'],undefined);
const sdk=load('src/utils/pluginHost.ts');const html=sdk.pluginFrameDocument('<h1>Example</h1>','channel-test');assert(html.includes("connect-src 'none'"));assert(html.includes("base-uri 'none'"));
const code=html.match(/<script>([\s\S]*?)<\/script>/)[1];
const sent=[],listeners={},timers=new Map();let nextTimer=0;const window={};const parent={postMessage:message=>sent.push(message)};
vm.runInNewContext(code,{window,parent,addEventListener:(name,callback)=>{listeners[name]=callback;},setTimeout:fn=>{const id=++nextTimer;timers.set(id,fn);return id;},clearTimeout:id=>timers.delete(id),Map,Set,Object,JSON,Promise,Error,TypeError,AbortController,DOMException});
(async()=>{const promise=window.PoemHost.settings.read();assert.equal(sent[0].method,'settings.read');assert.equal(sent[0].channel,'channel-test');listeners.message({source:{},data:{channel:'channel-test',id:'1',result:'forged'}});listeners.message({source:parent,data:{channel:'channel-test',id:'1',result:{model:'demo'}}});assert.equal((await promise).model,'demo');const denied=window.PoemHost.tools.call('session','Read',{file_path:'test'});listeners.message({source:parent,data:{channel:'channel-test',id:'2',error:{code:'plugin.permission_required',message:'The plugin must declare the required permission.',retryable:false,outcomeUnknown:false,requestId:denied.requestId}}});await assert.rejects(()=>denied,error=>error instanceof window.PoemHost.HostError&&error.code==='plugin.permission_required'&&error.requestId===denied.requestId&&!error.outcomeUnknown);assert(!('invoke' in window.PoemHost));
assert.equal(Object.isFrozen(window.PoemHost.context),true);
const cases = [
 [()=>window.PoemHost.commands.register({name:'review',content:'Review'}),'commands.register',{name:'review',content:'Review'}],
 [()=>window.PoemHost.commands.register({name:'review',content:'Updated',description:'Review changes',activateMcp:['own-server']},'revision'),'commands.register',{name:'review',content:'Updated',description:'Review changes',activateMcp:['own-server'],expectedRevision:'revision'}],
 [()=>window.PoemHost.commands.list(),'commands.list',{}],
 [()=>window.PoemHost.commands.remove('review','revision'),'commands.remove',{name:'review',expectedRevision:'revision'}],
 [()=>window.PoemHost.describe(),'host.describe',{}],
 [()=>window.PoemHost.workspace.panels.create('session',{id:'slides',title:'Slides',html:'<h1>Slides</h1>'}),'workspace.panels.create',{sessionId:'session',id:'slides',title:'Slides',html:'<h1>Slides</h1>'}],
 [()=>window.PoemHost.workspace.panels.list('session'),'workspace.panels.list',{sessionId:'session'}],
 [()=>window.PoemHost.workspace.panels.open('session','slides'),'workspace.panels.open',{sessionId:'session',id:'slides'}],
 [()=>window.PoemHost.workspace.panels.rename('session','slides','Deck'),'workspace.panels.rename',{sessionId:'session',id:'slides',title:'Deck'}],
 [()=>window.PoemHost.workspace.panels.remove('session','slides'),'workspace.panels.remove',{sessionId:'session',id:'slides'}],
 [()=>window.PoemHost.chat.cards.upsert('session',{id:'summary',title:'Done',body:'Result',panelId:'slides'}),'chat.cards.upsert',{sessionId:'session',id:'summary',title:'Done',body:'Result',panelId:'slides'}],
 [()=>window.PoemHost.chat.cards.list('session'),'chat.cards.list',{sessionId:'session'}],
 [()=>window.PoemHost.chat.cards.remove('session','summary'),'chat.cards.remove',{sessionId:'session',id:'summary'}],
 [()=>window.PoemHost.chat.exportMarkdown('session'),'chat.exportMarkdown',{sessionId:'session'}],
 [()=>window.PoemHost.chat.copy('session'),'chat.copy',{sessionId:'session'}],
 [()=>window.PoemHost.chat.delete('session'),'chat.delete',{sessionId:'session'}],
 [()=>window.PoemHost.tasks.status('previous'),'tasks.status',{requestId:'previous'}],
 [()=>window.PoemHost.tasks.status('previous',{method:'tools.call',params:{name:'Read'}}),'tasks.status',{requestId:'previous',originalRequest:{method:'tools.call',params:{name:'Read'}}}],
 [()=>window.PoemHost.tasks.cancel('previous'),'tasks.cancel',{requestId:'previous'}],
 [()=>window.PoemHost.storage.migrations.status(),'storage.migrations.status',{}],
 [()=>window.PoemHost.storage.migrations.preview(),'storage.migrations.preview',{}],
 [()=>window.PoemHost.storage.migrations.snapshot(['draft']),'storage.migrations.snapshot',{keys:['draft']}],
 [()=>window.PoemHost.storage.migrations.commit({expectedRevision:'initial',fromVersion:0,toVersion:1,changes:[]}),'storage.migrations.commit',{expectedRevision:'initial',fromVersion:0,toVersion:1,changes:[]}],
 [()=>window.PoemHost.storage.migrations.recover({revision:'owned',keys:['draft']},{confirm:true}),'storage.migrations.recover',{preview:{revision:'owned',keys:['draft']},confirm:true}],
 [()=>window.PoemHost.storage.migrations.restoreBackup({revision:'opaque',keys:['draft']},{confirm:true}),'storage.migrations.restoreBackup',{preview:{revision:'opaque',keys:['draft']},confirm:true}],
 [()=>window.PoemHost.storage.migrations.releaseBackup({revision:'owned',keys:['draft']},{confirm:true}),'storage.migrations.releaseBackup',{preview:{revision:'owned',keys:['draft']},confirm:true}],
 [()=>window.PoemHost.storage.set('draft',{slide:1}),'storage.set',{key:'draft',value:{slide:1}}],
 [()=>window.PoemHost.storage.get('draft'),'storage.get',{key:'draft'}],
 [()=>window.PoemHost.storage.readVersioned('draft'),'storage.readVersioned',{key:'draft'}],
 [()=>window.PoemHost.storage.compareAndSet('draft','initial',{v:1}),'storage.compareAndSet',{key:'draft',expectedRevision:'initial',value:{v:1}}],
 [()=>window.PoemHost.storage.compareAndRemove('draft','initial'),'storage.compareAndSet',{key:'draft',expectedRevision:'initial',remove:true}],
 [()=>window.PoemHost.settings.describe({keys:['language']}),'settings.describe',{keys:['language']}],
 [()=>window.PoemHost.tools.describe(),'tools.describe',{}],
 [()=>window.PoemHost.mcp.resources.read('demo','test://one'),'mcp.resources.read',{id:'demo',uri:'test://one'}],
 [()=>window.PoemHost.mcp.prompts.get('demo','review',{code:'x'}),'mcp.prompts.get',{id:'demo',name:'review',arguments:{code:'x'}}],
 [()=>window.PoemHost.documents.open('report.pdf',{sessionId:'session',kind:'pdf'}),'documents.open',{path:'report.pdf',sessionId:'session',kind:'pdf'}],
 [()=>window.PoemHost.navigation.open('https://example.com','external'),'navigation.open',{url:'https://example.com',mode:'external'}],
 [()=>window.PoemHost.workspace.actions.register({id:'report',title:'Report',target:{type:'pdf',path:'report.pdf'}}),'workspace.actions.register',{id:'report',title:'Report',target:{type:'pdf',path:'report.pdf'}}],
 [()=>window.PoemHost.workspace.actions.list(),'workspace.actions.list',{}],
 [()=>window.PoemHost.workspace.actions.remove('report'),'workspace.actions.remove',{id:'report'}],
 [()=>window.PoemHost.extensions.install('local.json',{kind:'mcp',id:'server'}),'extensions.install',{source:'local.json',kind:'mcp',id:'server'}],
 [()=>window.PoemHost.skills.install('SKILL.md','demo'),'skills.install',{source:'SKILL.md',id:'demo'}],
 [()=>window.PoemHost.skills.remove('demo'),'skills.remove',{id:'demo'}],
 [()=>window.PoemHost.skills.enable('demo',false),'skills.enable',{id:'demo',enabled:false}],
 [()=>window.PoemHost.mcp.install('mcp.json','demo'),'mcp.install',{source:'mcp.json',id:'demo'}],
 [()=>window.PoemHost.mcp.remove('demo'),'mcp.remove',{id:'demo'}],
 [()=>window.PoemHost.mcp.enable('demo',true),'mcp.enable',{id:'demo',enabled:true}],
 [()=>window.PoemHost.mcp.reconnect('demo'),'mcp.reconnect',{id:'demo'}],
 [()=>window.PoemHost.chat.get('session'),'chat.get',{sessionId:'session'}],
 [()=>window.PoemHost.chat.rename('session','renamed'),'chat.rename',{sessionId:'session',title:'renamed'}],
 [()=>window.PoemHost.workspace.current(),'workspace.current',{}],
 [()=>window.PoemHost.workspace.open('session'),'workspace.open',{sessionId:'session'}],
 [()=>window.PoemHost.agents.run('session','reviewer','review code',{description:'Review'}),'tools.call',{sessionId:'session',name:'Agent',input:{subagent_type:'reviewer',prompt:'review code',description:'Review'}}],
];
for (const [invoke, method, params] of cases) {
 const request = invoke(), message=sent.at(-1);
 assert.match(request.requestId, /^\d{13}:channel-test:\d+$/);
 assert.equal(message.params._requestId,request.requestId);
 assert.equal(message.method,method);
 const semantic=JSON.parse(JSON.stringify(message.params));delete semantic._requestId;assert.deepEqual(semantic,params);
 listeners.message({source:parent,data:{channel:'channel-test',id:message.id,result:{ok:true}}});
 assert.equal((await request).ok,true);
}
const fallback=window.PoemHost.settings.read();const fallbackMessage=sent.at(-1);listeners.message({source:parent,data:{channel:'channel-test',id:fallbackMessage.id,error:'api_key=DO_NOT_EXPORT D:/private'}});await assert.rejects(()=>fallback,error=>error.code==='plugin.internal'&&!error.message.includes('DO_NOT_EXPORT')&&error.outcomeUnknown===true);
const timeoutRequest=window.PoemHost.tools.call('session','Write',{content:'private'});timers.get(nextTimer)();timers.delete(nextTimer);await assert.rejects(()=>timeoutRequest,error=>error.code==='plugin.timeout'&&error.outcomeUnknown===true&&error.retryable===false&&error.requestId===timeoutRequest.requestId);
const bridgeErrors=load('src/utils/pluginHostErrors.ts');const trustedApi=load('src/utils/pluginHost.ts',{'@tauri-apps/api/core':{invoke:async()=>{throw {code:'plugin.permission_denied',message:'Permission denied.',outcomeUnknown:false,retryable:false,requestId:'123:shared'};}},'./pluginHostErrors':bridgeErrors});await assert.rejects(()=>trustedApi.pluginHost('demo').request('settings.read'),error=>error instanceof bridgeErrors.PluginHostError&&String(error)==='HostError: Permission denied.'&&error.code==='plugin.permission_denied'&&error.requestId==='123:shared');const normalized=bridgeErrors.toPluginHostError(new Error('token=DO_NOT_EXPORT'),'123:example',true);assert.equal(normalized.outcomeUnknown,true);assert.equal(normalized.retryable,false);assert(!JSON.stringify(normalized).includes('DO_NOT_EXPORT'));assert.equal(bridgeErrors.toPluginHostError({code:'plugin.timeout',message:'Safe timeout',outcomeUnknown:true,retryable:true},'123:example').retryable,false);
const cleaned=[];const scope=window.PoemHost.lifecycle.createScope();scope.add(()=>cleaned.push('first'));scope.add({dispose(){cleaned.push('second');}});await scope.dispose();await scope.dispose();assert.deepEqual(cleaned,['second','first']);assert.equal(scope.disposed,true);
const late=[];scope.add(()=>late.push('released'));await Promise.resolve();assert.deepEqual(late,['released']);
window.PoemHost.lifecycle.onDispose(()=>cleaned.push('page'));
const pendingRequest=window.PoemHost.storage.get('pending');const rejected=assert.rejects(()=>pendingRequest,error=>error instanceof window.PoemHost.HostError&&error.code==='plugin.disposed'&&error.outcomeUnknown&&error.requestId===pendingRequest.requestId);
listeners.message({source:{},data:{channel:'channel-test',event:'host-dispose'}});assert.equal(window.PoemHost.lifecycle.disposed,false);
listeners.message({source:parent,data:{channel:'channel-test',event:'host-dispose'}});await rejected;await window.PoemHost.lifecycle.dispose();
assert.equal(window.PoemHost.lifecycle.disposed,true);assert.equal(window.PoemHost.lifecycle.signal.aborted,true);assert.equal(cleaned.at(-1),'page');
assert.ok(sent.some(message=>message.event==='cancel-request'&&message.requestId===pendingRequest.requestId));assert.throws(()=>window.PoemHost.storage.get('after-close'),/disposed/);
console.log('PASS: enabled page registry, dynamic navigation, active highlighting, sandbox CSP, SDK source binding, structured/redacted errors, timeout/disposal unknown outcomes and no automatic retry');})().catch(e=>{console.error(e);process.exitCode=1;});
