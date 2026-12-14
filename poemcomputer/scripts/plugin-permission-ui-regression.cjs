const fs=require('node:fs'),path=require('node:path'),vm=require('node:vm'),assert=require('node:assert/strict');
const ui=path.resolve(__dirname,'../crates/poem-gui/ui'),ts=require(path.join(ui,'node_modules/typescript'));
const scopeModule={exports:{}};vm.runInNewContext(ts.transpileModule(fs.readFileSync(path.join(ui,'src/utils/pluginWorkspaceScope.ts'),'utf8'),{compilerOptions:{module:ts.ModuleKind.CommonJS,target:ts.ScriptTarget.ES2022}}).outputText,{module:scopeModule,exports:scopeModule.exports});let liveWorkspace='D:/test';const configStore=selector=>selector(configStore.getState());configStore.getState=()=>({config:{working_directory:liveWorkspace}});
const el=(type,props)=>({type,props});
const find=(node,test)=>{if(!node||typeof node!=='object')return;if(test(node))return node;for(const c of [node.props?.children].flat(Infinity)){const r=find(c,test);if(r)return r;}};
const text=node=>typeof node==='string'?node:[node?.props?.children].flat(Infinity).map(c=>typeof c==='object'?text(c):c||'').join('');
function harness(file,deps){let slots=[],cursor=0,effects=[];const react={useState(initial){const n=cursor++;if(!(n in slots))slots[n]=initial;return [slots[n],v=>{slots[n]=typeof v==='function'?v(slots[n]):v;}];},useRef(value){const n=cursor++;return slots[n]??(slots[n]={current:value});},useCallback(fn){cursor++;return fn;},useEffect(fn,keys){const n=cursor++,previous=slots[n];if(!previous||keys.some((k,i)=>k!==previous.keys[i])){effects.push(()=>{previous?.cleanup?.();slots[n]={keys,cleanup:fn()};});}}};const m={exports:{}};const code=ts.transpileModule(fs.readFileSync(path.join(ui,file),'utf8'),{compilerOptions:{module:ts.ModuleKind.CommonJS,jsx:ts.JsxEmit.ReactJSX,target:ts.ScriptTarget.ES2022}}).outputText;vm.runInNewContext(code,{module:m,exports:m.exports,require:name=>({'../../stores/useConfigStore':{useConfigStore:configStore},'../../utils/pluginWorkspaceScope':scopeModule.exports,'react':react,'react/jsx-runtime':{jsx:el,jsxs:el},...deps}[name]||{}),setInterval:()=>1,clearInterval(){},console,document:{activeElement:null},window:{dispatchEvent(){}},Event:class{}});return {render(name,props){cursor=0;effects=[];const tree=m.exports[name](props);effects.forEach(fn=>fn());return tree;}};}
(async()=>{
let queue=[],saved=[],calls=[],listeners={};const invoke=async(cmd,args)=>{calls.push([cmd,args]);if(cmd==='list_plugin_host_permission_requests')return [...queue];if(cmd==='respond_plugin_host_permission'){const r=queue.find(x=>x.id===args.requestId);if(args.decision.endsWith('always'))saved.push({scope:r.scope,method:r.method,resource:r.resources[0],effect:args.decision.startsWith('allow')?'allow':'deny'});queue=queue.filter(x=>x.id!==args.requestId);return;}throw Error(cmd);};
const deps={'@tauri-apps/api/core':{invoke},'@tauri-apps/api/event':{listen:async(name,fn)=>{listeners[name]=fn;return()=>{};}},'../../utils/errors':{formatInvokeError:String}};
const h=harness('src/components/plugins/PluginPermissionPrompt.tsx',deps);const render=()=>h.render('PluginPermissionPrompt');const flush=()=>new Promise(resolve=>setImmediate(resolve));
render();await flush();assert.equal(render(),null);
for(const [choice,duration,decision,expected] of [['仅允许一次',null,'allow_once',0],['拒绝一次',null,'deny_once',0],['按所选期限允许','allow_session','allow_session',0],['按所选期限允许','allow_15m','allow_15m',0],['按所选期限允许','allow_always','allow_always',1],['加入黑名单',null,'deny_always',2]]){
queue.push({id:String(calls.length),pluginId:'demo',pluginName:'Demo',workspace:'D:/test',scope:'host.settings.write',method:'settings.patch',resources:['workspace:theme']});listeners['plugin-host-permission-requested']();await flush();let tree=render();assert(find(tree,n=>n.props?.role==='alertdialog'));if(duration){const select=find(tree,n=>n.type==='select'&&n.props?.['aria-label']==='授权有效期');assert(select);select.props.onChange({target:{value:duration}});tree=render();assert.equal(find(tree,n=>n.type==='select'&&n.props?.['aria-label']==='授权有效期').props.value,duration);}const button=find(tree,n=>n.type==='button'&&text(n)===choice);assert(button);await button.props.onClick();assert.equal(calls.filter(([cmd])=>cmd==='respond_plugin_host_permission').at(-1)[1].decision,decision);await flush();tree=render();await flush();assert.equal(queue.length,0);assert.equal(saved.length,expected);assert.equal(render(),null);
}
assert.equal(saved[0].resource,'workspace:theme');assert.equal(saved[0].effect,'allow');assert.equal(saved[1].effect,'deny');
// A previous permanent selection and late response error must not leak into
// the next request, including requests advanced by another native window.
let raceQueue=[{id:'old-request',pluginId:'old-plugin',pluginName:'Old',workspace:'D:/test',scope:'host.settings.read',method:'settings.read',resources:['theme']}];
let rejectOld,resolveNew;let responseCount=0;const raceEvents={};
const race=harness('src/components/plugins/PluginPermissionPrompt.tsx',{
 '@tauri-apps/api/core':{invoke:async(cmd)=>{
  if(cmd==='list_plugin_host_permission_requests')return [...raceQueue];
  if(cmd==='respond_plugin_host_permission')return new Promise((resolve,reject)=>{responseCount++;if(responseCount===1)rejectOld=reject;else resolveNew=resolve;});
  throw Error(cmd);
 }},
 '@tauri-apps/api/event':{listen:async(name,fn)=>{raceEvents[name]=fn;return()=>{};}},
 '../../utils/errors':{formatInvokeError:String}
});
const raceRender=()=>race.render('PluginPermissionPrompt');raceRender();await flush();raceRender();let raceTree=raceRender();
find(raceTree,n=>n.type==='select').props.onChange({target:{value:'allow_always'}});raceTree=raceRender();
assert.equal(find(raceTree,n=>n.type==='select').props.value,'allow_always');
find(raceTree,n=>n.props?.['data-deny']!==undefined).props.onClick();assert.equal(typeof rejectOld,'function');
raceQueue=[{...raceQueue[0],id:'new-request',pluginId:'new-plugin',pluginName:'New'}];
raceEvents['plugin-host-permission-requested']();await flush();raceRender();raceTree=raceRender();
assert.equal(find(raceTree,n=>n.type==='select').props.value,'allow_session');
assert.equal(find(raceTree,n=>n.props?.['data-deny']!==undefined).props.disabled,false,'new request must not inherit old busy state');
const newDeny=find(raceTree,n=>n.props?.['data-deny']!==undefined);newDeny.props.onClick();newDeny.props.onClick();assert.equal(responseCount,2,'only one submission per current request');
rejectOld(Error('OLD_RESPONSE_ERROR'));await flush();raceTree=raceRender();
assert(!text(raceTree).includes('OLD_RESPONSE_ERROR'));assert(text(raceTree).includes('new-plugin'));
assert.equal(find(raceTree,n=>n.props?.['data-deny']!==undefined).props.disabled,true,'old finally must not clear new request busy state');
raceQueue=[];resolveNew();await flush();raceRender();assert.equal(raceRender(),null);
let editorRules=[];const editorEvents={};const desc={permissionSessionId:'test-application-session',revision:'revision-1',workspace:'D:/test',requested:['host.settings.read'],granted:[],methods:['settings.read'],rules:[],permissionCatalog:[{scope:'host.settings.read',label:'读取设置',resources:'theme',methods:['settings.read']}]};const editor=harness('src/components/plugins/PluginPermissionEditor.tsx',{'@tauri-apps/api/core':{invoke:async(cmd,args)=>{if(cmd==='list_plugin_permission_audit')return [{method:'settings.read',scope:'host.settings.read',allowed:true,reason:'authorized',resourceCount:1,timestamp:1}];if(cmd==='reset_plugin_host_permissions'){assert.equal(args.revision,'revision-1');desc.rules=[];desc.granted=[];editorRules=[];return;}assert.equal(cmd,'set_plugin_host_rules');assert.equal(args.revision,'revision-1');assert.deepEqual(JSON.parse(JSON.stringify(args.expectedRules)),JSON.parse(JSON.stringify(desc.rules)));editorRules=args.rules;desc.rules=editorRules;}},'@tauri-apps/api/event':{listen:async(name,fn)=>{editorEvents[name]=fn;return()=>{};}},'../../utils/pluginHost':{pluginHost:()=>({describe:async()=>desc})},'./PluginPermissionPrompt':{permissionNames:{'host.settings.read':'读取设置'}},'../../utils/errors':{formatInvokeError:String}});
const erender=()=>editor.render('PluginPermissionEditor',{pluginId:'demo'});erender();await flush();let tree=erender();find(tree,n=>n.props?.['aria-label']==='规则资源').props.onChange({target:{value:'theme'}});tree=erender();find(tree,n=>n.type==='button'&&text(n)==='添加规则').props.onClick();tree=erender();await find(tree,n=>n.type==='button'&&text(n)==='保存规则').props.onClick();await flush();assert.equal(editorRules.length,1);assert.equal(editorRules[0].resource,'theme');assert.equal(editorRules[0].resourceMatch,'exact');assert.equal(editorRules[0].lease.sessionId,desc.permissionSessionId);assert.equal(editorRules[0].lease.expiresAt,null);assert(Number.isInteger(editorRules[0].lease.issuedAt));assert(Math.abs(editorRules[0].lease.issuedAt-Math.floor(Date.now()/1000))<=1);tree=erender();find(tree,n=>n.type==='button'&&text(n)==='删除').props.onClick();tree=erender();await find(tree,n=>n.type==='button'&&text(n)==='保存规则').props.onClick();await flush();assert.equal(editorRules.length,0);
tree=erender();find(tree,n=>n.props?.['aria-label']==='资源匹配模式').props.onChange({target:{value:'glob'}});
// Exercise actual editor metadata construction rather than fabricating leases in invoke.
tree=erender();find(tree,n=>n.props?.['aria-label']==='规则有效期').props.onChange({target:{value:'900'}});find(tree,n=>n.props?.['aria-label']==='规则资源').props.onChange({target:{value:'theme'}});tree=erender();find(tree,n=>n.type==='button'&&text(n)==='添加规则').props.onClick();tree=erender();await find(tree,n=>n.type==='button'&&text(n)==='保存规则').props.onClick();await flush();assert.equal(editorRules.length,1);assert.equal(editorRules[0].lease.sessionId,null);assert.equal(editorRules[0].lease.expiresAt-editorRules[0].lease.issuedAt,900);assert.equal(editorRules[0].resourceMatch,'glob');assert(Math.abs(editorRules[0].lease.issuedAt-Math.floor(Date.now()/1000))<=1);tree=erender();assert(text(tree).includes('到 '));find(tree,n=>n.type==='button'&&text(n)==='删除').props.onClick();tree=erender();await find(tree,n=>n.type==='button'&&text(n)==='保存规则').props.onClick();await flush();assert.equal(editorRules.length,0);
tree=erender();await find(tree,n=>n.type==='button'&&text(n)==='加载调用记录').props.onClick();await flush();tree=erender();assert(text(tree).includes('settings.read'));assert(text(tree).includes('已授权'));
find(tree,n=>n.props?.['aria-label']==='规则资源').props.onChange({target:{value:'language'}});tree=erender();find(tree,n=>n.type==='button'&&text(n)==='添加规则').props.onClick();erender();desc.rules=[{scope:'host.settings.read',method:'settings.read',resource:'external',effect:'deny'}];editorEvents['plugin-host-grants-changed']({payload:{pluginId:'demo'}});await flush();tree=erender();assert(text(tree).includes('权限已在其他窗口修改'));assert.equal(find(tree,n=>n.type==='button'&&text(n)==='保存规则').props.disabled,true);
await find(tree,n=>n.type==='button'&&text(n)==='重新加载权限').props.onClick();await flush();tree=erender();assert(text(tree).includes('external'));assert(!text(tree).includes('权限已在其他窗口修改'));
find(tree,n=>n.type==='button'&&text(n)==='撤销全部并恢复询问').props.onClick();tree=erender();await find(tree,n=>n.type==='button'&&text(n)==='确认清空权限').props.onClick();await flush();tree=erender();assert.equal(editorRules.length,0);assert(text(tree).includes('暂无细分规则'));
let oldAuditResolve,newAuditResolve,auditCalls=0;
const switched=harness('src/components/plugins/PluginPermissionEditor.tsx',{
 '@tauri-apps/api/core':{invoke:(cmd,args)=>{assert.equal(cmd,'list_plugin_permission_audit');auditCalls++;return new Promise(resolve=>{if(args.pluginId==='old')oldAuditResolve=resolve;else newAuditResolve=resolve;});}},
 '@tauri-apps/api/event':{listen:async()=>()=>{}},
 '../../utils/pluginHost':{pluginHost:id=>({describe:async()=>({...desc,pluginId:id,workspace:liveWorkspace,rules:[]})})},
 './PluginPermissionPrompt':{permissionNames:{}},'../../utils/errors':{formatInvokeError:String}
});
const switchRender=id=>switched.render('PluginPermissionEditor',{pluginId:id});
switchRender('old');await flush();let oldTree=switchRender('old');
const oldLoad=find(oldTree,n=>n.type==='button'&&text(n)==='加载调用记录');
const oldAction=oldLoad.props.onClick();oldLoad.props.onClick();assert.equal(auditCalls,1,'duplicate click must not dispatch twice');
const transitionTree=switchRender('new');assert(!find(transitionTree,n=>n.type==='button'&&text(n)==='保存规则'),'first changed-plugin render must not expose old permission draft');await flush();let newTree=switchRender('new');
const newAction=find(newTree,n=>n.type==='button'&&text(n)==='加载调用记录').props.onClick();
oldAuditResolve([{method:'OLD_AUDIT',scope:'host.settings.read',allowed:true,reason:'authorized',resourceCount:1,timestamp:1}]);await oldAction;await flush();
newTree=switchRender('new');assert(!text(newTree).includes('OLD_AUDIT'));assert.equal(find(newTree,n=>n.type==='button'&&text(n)==='加载调用记录').props.disabled,true,'old finally must not release new action');
newAuditResolve([{method:'NEW_AUDIT',scope:'host.settings.read',allowed:true,reason:'authorized',resourceCount:1,timestamp:1}]);await newAction;await flush();newTree=switchRender('new');assert(text(newTree).includes('NEW_AUDIT'));
const workspaceAction=find(newTree,n=>n.type==='button'&&text(n)==='加载调用记录').props.onClick();
liveWorkspace='D:/different';newAuditResolve([{method:'STALE_WORKSPACE_AUDIT',scope:'host.settings.read',allowed:true,reason:'authorized',resourceCount:1,timestamp:1}]);await workspaceAction;await flush();
newTree=switchRender('new');assert(!text(newTree).includes('STALE_WORKSPACE_AUDIT'));await flush();newTree=switchRender('new');assert(text(newTree).includes('D:/different'));assert(!text(newTree).includes('NEW_AUDIT'));
liveWorkspace='D:/test';
let ownSaveResolve;const ownEvents={};const ownDesc={...desc,rules:[],granted:[]};
const own=harness('src/components/plugins/PluginPermissionEditor.tsx',{
 '@tauri-apps/api/core':{invoke:(cmd,args)=>{assert.equal(cmd,'set_plugin_host_rules');ownDesc.rules=args.rules;ownEvents['plugin-host-grants-changed']({payload:{pluginId:'own'}});return new Promise(resolve=>{ownSaveResolve=resolve;});}},
 '@tauri-apps/api/event':{listen:async(name,fn)=>{ownEvents[name]=fn;return()=>{};}},
 '../../utils/pluginHost':{pluginHost:()=>({describe:async()=>ownDesc})},
 './PluginPermissionPrompt':{permissionNames:{}},'../../utils/errors':{formatInvokeError:String}
});
const ownRender=()=>own.render('PluginPermissionEditor',{pluginId:'own'});
ownRender();await flush();let ownTree=ownRender();
find(ownTree,n=>n.props?.['aria-label']==='规则资源').props.onChange({target:{value:'theme'}});ownTree=ownRender();
find(ownTree,n=>n.type==='button'&&text(n)==='添加规则').props.onClick();ownTree=ownRender();
find(ownTree,n=>n.type==='button'&&text(n)==='保存规则').props.onClick();await flush();
ownDesc.granted=['host.settings.read'];
ownSaveResolve();await flush();ownTree=ownRender();
assert(!text(ownTree).includes('权限已在其他窗口修改'),'own native event must not leave a false conflict after save');
assert.equal(find(ownTree,n=>n.type==='input'&&n.props?.type==='checkbox').props.checked,true,'deferred refresh must retain latest native grants rather than old save snapshot');
console.log('PASS: permission editor plugin/workspace delayed result isolation, duplicate dispatch and old-finally ownership; existing prompt/editor regression cases passed');
})().catch(e=>{console.error(e);process.exitCode=1;});


