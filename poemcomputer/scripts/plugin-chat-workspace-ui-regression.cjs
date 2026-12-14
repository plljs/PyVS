// Run production card hooks with out-of-order native replies and permission failures.
const fs=require('node:fs'),path=require('node:path'),vm=require('node:vm'),assert=require('node:assert/strict');
const ui=path.resolve(__dirname,'../crates/poem-gui/ui'),ts=require(path.join(ui,'node_modules/typescript'));
const slots=[],effects=[],pending=[],events=new Map(),native=new Map(),calls=[],handoffs=[],toasts=[];
let cursor=0,workspace='D:/A',deny=false,requestGate=null;
const hooks={
 useState(initial){const i=cursor++;if(!(i in slots))slots[i]=initial;return [slots[i],value=>slots[i]=typeof value==='function'?value(slots[i]):value];},
 useEffect(fn,deps){const i=cursor++,old=slots[i];if(!old||deps.some((v,n)=>v!==old.deps[n]))effects.push(()=>{old?.cleanup?.();slots[i]={deps,cleanup:fn()};});},
 useCallback(fn,deps){const i=cursor++,old=slots[i];if(!old||deps.some((v,n)=>v!==old.deps[n]))slots[i]={deps,fn};return slots[i].fn;},
 useRef(initial){const i=cursor++;return slots[i]||(slots[i]={current:initial});},
};
const el=(type,props,key)=>({type,props,key});
const config=selector=>selector(config.getState());config.getState=()=>({config:{working_directory:workspace}});
const revocations={exports:{}};
vm.runInNewContext(ts.transpileModule(fs.readFileSync(path.join(ui,'src/utils/pluginRevocations.ts'),'utf8'),{compilerOptions:{module:ts.ModuleKind.CommonJS,target:ts.ScriptTarget.ES2022}}).outputText,{module:revocations,exports:revocations.exports});
const authority=new revocations.exports.PluginRevocations();authority.revoke('*');authority.allow('demo');assert(!authority.isBlocked('demo'));assert(authority.isBlocked('other'));authority.revoke('demo');assert(authority.isBlocked('demo'));authority.allow('demo');authority.revoke('*');assert(authority.isBlocked('demo'));authority.allow('*');assert(!authority.isBlocked('other'));
const dependencies={
 '../../utils/pluginRevocations':revocations.exports,
 react:hooks,'react/jsx-runtime':{jsx:el,jsxs:el},
 '@tauri-apps/api/core':{invoke:(command,params)=>{assert.equal(command,'load_plugin_chat_workspace');return new Promise(resolve=>pending.push({params,resolve}));}},
 '@tauri-apps/api/event':{listen:async(event,fn)=>{native.set(event,fn);return ()=>{if(native.get(event)===fn)native.delete(event);};}},
 '../../utils/pluginCatalog':{loadPluginCatalog:async()=>({items:[{id:'demo',kind:'plugin',enabled:true},{id:'disabled',kind:'plugin',enabled:false}]})},
 '../../utils/pluginHost':{pluginHost:pluginId=>({request:async(method,params)=>{calls.push({pluginId,method,params});if(deny)throw new Error('Permission denied');if(requestGate)await requestGate;return {id:params.id,sessionId:params.sessionId};}})},
 '../../utils/pluginWorkspace':{applyPluginWorkspaceResult:async(...args)=>handoffs.push(args)},
 '../../stores/usePluginWorkspaceStore':{sameWorkspace:(a,b)=>a===b},
 '../../stores/useConfigStore':{useConfigStore:config},
 '../../stores/useUIStore':{useUIStore:{getState:()=>({addToast:toast=>toasts.push(toast)})}},
 './PluginFrame':{PluginFrame:'isolated-plugin-frame'},
 '../../i18n':{useI18n:()=>({t:key=>key})},
};
const loader={exports:{}};
vm.runInNewContext(ts.transpileModule(fs.readFileSync(path.join(ui,'src/utils/pluginChatContributions.ts'),'utf8'),{compilerOptions:{module:ts.ModuleKind.CommonJS,target:ts.ScriptTarget.ES2022}}).outputText,{module:loader,exports:loader.exports,require:key=>key==='@tauri-apps/api/core'?dependencies[key]:dependencies['../../stores/usePluginWorkspaceStore']});
dependencies['../../utils/pluginChatContributions']=loader.exports;
const mod={exports:{}};
vm.runInNewContext(ts.transpileModule(fs.readFileSync(path.join(ui,'src/components/plugins/PluginChatWorkspace.tsx'),'utf8'),{compilerOptions:{module:ts.ModuleKind.CommonJS,jsx:ts.JsxEmit.ReactJSX,target:ts.ScriptTarget.ES2022}}).outputText,{module:mod,exports:mod.exports,require:key=>{assert(key in dependencies,key);return dependencies[key];},console,CustomEvent:class{constructor(type,options){this.type=type;this.detail=options?.detail;}},window:{dispatchEvent(){},addEventListener:(event,fn)=>events.set(event,fn),removeEventListener:event=>events.delete(event)},navigator:{clipboard:{writeText:async()=>{}}}});
function render(sessionId){cursor=0;const tree=mod.exports.PluginChatCards({sessionId});while(effects.length)effects.shift()();return tree;}
function nodes(node,test){if(!node||typeof node!=='object')return [];return [...(test(node)?[node]:[]),...[node.props?.children].flat(Infinity).flatMap(child=>nodes(child,test))];}
function result(request,title){request.resolve({pluginId:'demo',workspace,sessionId:request.params.sessionId,revision:'r',panels:[{id:'deck',title:'Deck',html:'<h1>Deck</h1>'}],cards:[{id:'card',title,body:'Summary',html:'<b>Custom</b>',panelId:'deck'}]});}
const tick=()=>new Promise(setImmediate);
(async()=>{
 render('A');await tick();const stale=pending.shift();assert.equal(stale.params.pluginId,'demo');
 workspace='D:/B';render('B');await tick();const current=pending.shift();assert.equal(current.params.sessionId,'B');
 result(current,'Current card');await tick();let tree=render('B');assert(JSON.stringify(tree).includes('Current card'));
 stale.resolve({pluginId:'demo',workspace:'D:/A',panels:[],cards:[{id:'old',title:'Stale',body:'Old'}]});await tick();tree=render('B');assert(!JSON.stringify(tree).includes('Stale'));
 const frame=nodes(tree,n=>n.type==='isolated-plugin-frame')[0];assert(frame);assert.equal(frame.props.sessionId,'B');assert.equal(frame.props.placement,'chat-card');
 const open=nodes(tree,n=>n.type==='button'&&n.props.children==='在右侧打开 →')[0];assert(open);open.props.onClick();await tick();assert.equal(calls.at(-1).method,'workspace.panels.open');assert.equal(calls.at(-1).params.sessionId,'B');assert.equal(handoffs.length,1);
 deny=true;tree=render('B');nodes(tree,n=>n.type==='button'&&n.props.children==='在右侧打开 →')[0].props.onClick();await tick();assert.equal(handoffs.length,1);assert.match(toasts.at(-1).message,/Permission denied/);
 native.get('plugin-chat-workspace-changed')();await tick();result(pending.shift(),'Updated card');await tick();assert(JSON.stringify(render('B')).includes('Updated card'));
 native.get('plugin-chat-workspace-changed')();await tick();pending.shift().resolve({pluginId:'demo',workspace:'D:/wrong',sessionId:'B',revision:'r',panels:[],cards:[]});await tick();
 assert(JSON.stringify(render('B')).includes('plugins.workspace.chatRestoreUnavailable'),'failed restoration must show a warning even without cards');
 native.get('plugin-chat-workspace-changed')();await tick();result(pending.shift(),'Updated card');await tick();assert(!JSON.stringify(render('B')).includes('plugins.workspace.chatRestoreUnavailable'),'successful refresh clears the warning');
 assert.equal(pending.length,0);assert.equal(calls.length,2);
 // Two clicks before React rerenders must produce only one request. A late
 // result must not open an old session panel in a newly selected workspace.
 deny=false;let finish;requestGate=new Promise(resolve=>{finish=resolve;});
 tree=render('B');const delayedOpen=nodes(tree,n=>n.type==='button'&&n.props.children==='在右侧打开 →')[0];
 delayedOpen.props.onClick();delayedOpen.props.onClick();assert.equal(calls.length,3);
 workspace='D:/C';finish();await tick();assert.equal(handoffs.length,1,'old workspace action result cannot open a panel');
 render('C');await tick();result(pending.shift(),'New session card');await tick();assert(JSON.stringify(render('C')).includes('New session card'));
 requestGate=null;
 let revokedFinish;requestGate=new Promise(resolve=>{revokedFinish=resolve;});tree=render('C');
 const revokedOpen=nodes(tree,n=>n.type==='button'&&n.props.children==='在右侧打开 →')[0];revokedOpen.props.onClick();
 native.get('plugin-host-grants-changed')({payload:{pluginId:'demo',revoked:true}});
 assert.equal(render('C'),null,'revocation immediately removes text and HTML cards');revokedFinish();await tick();assert.equal(handoffs.length,1,'revoked action cannot deliver its result');assert.equal(pending.length,0,'revoked owner is not automatically reloaded');
 requestGate=null;native.get('plugin-host-grants-changed')({payload:{pluginId:'demo',revoked:false}});await tick();result(pending.shift(),'Granted card');await tick();assert(JSON.stringify(render('C')).includes('Granted card'));
 native.get('plugin-host-grants-changed')({payload:{pluginId:'*',revoked:true}});await tick();assert.equal(render('C'),null);assert.equal(pending.length,0);
 native.get('plugin-host-grants-changed')({payload:{pluginId:'demo',revoked:false}});await tick();result(pending.shift(),'Individually reauthorized');await tick();assert(JSON.stringify(render('C')).includes('Individually reauthorized'));
 workspace='D:/B';
 // An in-flight restored page must not win a race against permission revocation.
 slots.length=0;effects.length=0;pending.length=0;events.clear();native.clear();
 const resource={id:'plugin-panel:demo:B:deck',ownerPluginId:'demo',sessionId:'B',kind:'plugin',target:'deck',title:'Deck',pluginPanelId:'deck',revision:'r'};
 let panelKey;
 const renderPanel=()=>{
  cursor=0;const wrapper=mod.exports.PluginSidebarPanel({resource});
  if(panelKey!==wrapper.key){for(const slot of slots)slot?.cleanup?.();slots.length=0;effects.length=0;panelKey=wrapper.key;}
  cursor=0;const tree=wrapper.type(wrapper.props);while(effects.length)effects.shift()();return tree;
 };
 renderPanel();const restoring=pending.shift();assert(restoring);
 native.get('plugin-host-grants-changed')({payload:{pluginId:'demo',revoked:true}});
 result(restoring,'Late result');await tick();let panelTree=renderPanel();assert(JSON.stringify(panelTree).includes('重新加载需要再次授权'));assert.equal(nodes(panelTree,n=>n.type==='isolated-plugin-frame').length,0);
 events.get('poem-plugin-catalog-changed')();panelTree=renderPanel();assert.equal(pending.length,0);
 deny=true;nodes(panelTree,n=>n.type==='button')[0].props.onClick();await tick();panelTree=renderPanel();assert(JSON.stringify(panelTree).includes('Permission denied'));assert.equal(pending.length,0);
 deny=false;nodes(panelTree,n=>n.type==='button')[0].props.onClick();await tick();renderPanel();const reauthorized=pending.shift();assert(reauthorized);result(reauthorized,'Authorized');await tick();panelTree=renderPanel();assert.equal(nodes(panelTree,n=>n.type==='isolated-plugin-frame').length,1);
 native.get('plugin-host-grants-changed')({payload:{pluginId:'demo',revoked:true}});renderPanel();resource.pluginOpenToken=1;renderPanel();const freshOpen=pending.shift();assert(freshOpen);result(freshOpen,'Fresh open');await tick();assert.equal(nodes(renderPanel(),n=>n.type==='isolated-plugin-frame').length,1);
 native.get('plugin-contributions-cleared')({payload:{pluginId:'other'}});assert.equal(nodes(renderPanel(),n=>n.type==='isolated-plugin-frame').length,1);
 native.get('plugin-contributions-cleared')({payload:{pluginId:'demo'}});panelTree=renderPanel();assert.equal(nodes(panelTree,n=>n.type==='isolated-plugin-frame').length,0);assert(JSON.stringify(panelTree).includes('内容已清理'));
 nodes(panelTree,n=>n.type==='button')[0].props.onClick();await tick();renderPanel();result(pending.shift(),'Reopened');await tick();renderPanel();
 native.get('plugin-source-policy-changed')({payload:{revision:'new-policy'}});assert.equal(slots[0],null,'source policy invalidates old HTML immediately');renderPanel();const sourceRefresh=pending.shift();assert(sourceRefresh);result(sourceRefresh,'Policy checked');await tick();assert.equal(nodes(renderPanel(),n=>n.type==='isolated-plugin-frame').length,1);
 // Live store changes must suppress a reply even before React rerenders.
 native.get('plugin-chat-workspace-changed')({payload:{pluginId:'demo',sessionId:'B'}});renderPanel();const oldWorkspace=pending.shift();assert(oldWorkspace);
 workspace='D:/C';oldWorkspace.resolve({workspace:'D:/B',revision:'r',panels:[{id:'deck',title:'Old workspace',html:'old'}]});await tick();
 assert.equal(slots[0],null,'old workspace reply must not restore sidebar HTML');
 panelTree=renderPanel();assert.equal(nodes(panelTree,n=>n.type==='isolated-plugin-frame').length,0,'workspace identity remount hides previous HTML');
 console.log('PASS: persisted chat cards, disabled-plugin filtering, stale session isolation, sandbox context, authorized sidebar opening, permission denial, native refresh, revocation races and authorized tab reopening');
})().catch(error=>{console.error(error);process.exitCode=1;});
