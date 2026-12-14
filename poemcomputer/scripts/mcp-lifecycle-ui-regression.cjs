// Exercise the production panel hooks across workspace changes and out-of-order native replies.
const fs=require('node:fs'),path=require('node:path'),vm=require('node:vm'),assert=require('node:assert/strict');
const ui=path.resolve(__dirname,'../crates/poem-gui/ui');const ts=require(path.join(ui,'node_modules/typescript'));
const slots=[],effects=[],pending=[],mutations=[],listeners=new Map(),timers=new Map();let cursor=0,workspace='A',nextTimer=0;
const hooks={
 useState(initial){const index=cursor++;if(!(index in slots))slots[index]=initial;return [slots[index],value=>{slots[index]=typeof value==='function'?value(slots[index]):value;}];},
 useRef(initial){const index=cursor++;return slots[index]||(slots[index]={current:initial});},
 useEffect(action,deps){const index=cursor++,previous=slots[index];if(!previous||deps.some((value,i)=>value!==previous.deps[i]))effects.push(()=>{previous?.cleanup?.();slots[index]={deps,cleanup:action()};});},
};
const deps={'./McpSupervisorMaintenance':{McpSupervisorMaintenance:()=>null},react:hooks,'react/jsx-runtime':{jsx:(type,props)=>({type,props}),jsxs:(type,props)=>({type,props})},'../../stores/useConfigStore':{useConfigStore:selector=>selector({config:{working_directory:workspace}})},'../../stores/useUIStore':{useUIStore:()=>({addToast(){}})},'../../i18n':{useI18n:()=>({t:key=>key})},'../../utils/errors':{formatInvokeError:String},'../settings/SettingsFieldHelp':{},'lucide-react':new Proxy({},{get:(_,name)=>name}),'@tauri-apps/api/core':{invoke:(command,args)=>{if(command==='mcp_management_snapshot')return new Promise(resolve=>pending.push({workspace,resolve}));return new Promise((resolve,reject)=>mutations.push({command,args,resolve,reject}));}}};
const mod={exports:{}};vm.runInNewContext(ts.transpileModule(fs.readFileSync(path.join(ui,'src/components/plugins/McpConnectionsPanel.tsx'),'utf8'),{compilerOptions:{module:ts.ModuleKind.CommonJS,jsx:ts.JsxEmit.ReactJSX,target:ts.ScriptTarget.ES2022}}).outputText,{module:mod,exports:mod.exports,require:key=>{assert(key in deps,key);return deps[key];},window:{addEventListener:(key,fn)=>listeners.set(key,fn),removeEventListener:key=>listeners.delete(key),setInterval:fn=>{timers.set(++nextTimer,fn);return nextTimer;},clearInterval:id=>timers.delete(id)}});
function render(runEffects=true){cursor=0;const tree=mod.exports.McpConnectionsPanel();if(runEffects)while(effects.length)effects.shift()();return tree;}
function reply(request,name,status='connected'){request.resolve({workspace:request.workspace,status:[{id:'same',name,status,type:'stdio',disabled:status==='disabled'}],snapshot:{servers:[],instances:[],connected_count:status==='connected'?1:0,tool_cache_entries:0,cached_tool_count:0}});}
function nodes(value){if(!value||typeof value!=='object')return [];if(Array.isArray(value))return value.flatMap(nodes);return [value,...nodes(value.props?.children)];}
function refreshButton(){return nodes(render()).find(node=>node.type==='button'&&!node.props.title&&node.props.children?.type==='RefreshCw');}
(async()=>{
 render();const old=pending.shift();assert.equal(old.workspace,'A');
 workspace='B';render();const current=pending.shift();assert.equal(current.workspace,'B');
 reply(current,'workspace-B-server');await new Promise(setImmediate);render();
 reply(old,'workspace-A-server');await new Promise(setImmediate);let text=JSON.stringify(render());
 assert(text.includes('workspace-B-server'));assert(!text.includes('workspace-A-server'));
 listeners.get('poem-plugin-catalog-changed')();const changed=pending.shift();reply(changed,'external-change');await new Promise(setImmediate);text=JSON.stringify(render());assert(text.includes('external-change'));
 assert.equal(timers.size,1);for(const fn of timers.values())fn();assert.equal(pending.length,1);
 assert(JSON.stringify(render()).includes('mcp.title'),'polling must preserve the loaded panel');
 reply(pending.shift(),'poll-current');await new Promise(setImmediate);
 const refresh=refreshButton().props.onClick();const staleRefresh=pending.shift();
 const disconnect=nodes(render()).find(node=>node.type==='button'&&node.props.title==='mcp.quickDisconnect').props.onClick();
 assert.equal(mutations[0].command,'disconnect_mcp_server');assert.equal(refreshButton().props.disabled,true);
 assert.equal(mutations[0].args.expectedWorkspace,'B','actions must bind the workspace that produced the displayed snapshot');
 mutations.shift().resolve();await new Promise(setImmediate);reply(pending.shift(),'new-disconnected','disconnected');await disconnect;
 reply(staleRefresh,'stale-manual');await refresh;text=JSON.stringify(render());
 assert(text.includes('new-disconnected'));assert(!text.includes('stale-manual'));assert.equal(refreshButton().props.disabled,false);
 assert(!refreshButton().props.children.props.className.includes('animate-spin'));
 const disabled=refreshButton().props.onClick();reply(pending.shift(),'disabled-server','disabled');await disabled;
 assert.equal(nodes(render()).find(node=>node.type==='button'&&node.props.title==='mcp.state.enableBeforeConnect').props.disabled,true);
 const ready=refreshButton().props.onClick();reply(pending.shift(),'bound-B');await ready;
 workspace='C';const staleView=render(false);
 const staleAction=nodes(staleView).find(node=>node.type==='button'&&node.props.title==='mcp.quickDisconnect').props.onClick();
 assert.equal(mutations[0].args.expectedWorkspace,'B','a new render with old rows must retain their original workspace');
 while(effects.length)effects.shift()();mutations.shift().reject(Error('workspace context changed'));await staleAction;
 reply(pending.shift(),'workspace-C-server');await new Promise(setImmediate);text=JSON.stringify(render());assert(text.includes('workspace-C-server'));assert(!text.includes('bound-B'));
 console.log('PASS: workspace isolation, stale-reply rejection, external catalog refresh and runtime polling use coherent native snapshots');
})().catch(error=>{console.error(error);process.exitCode=1;});
