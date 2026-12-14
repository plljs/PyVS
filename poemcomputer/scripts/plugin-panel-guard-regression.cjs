const fs=require('node:fs'),path=require('node:path'),vm=require('node:vm'),assert=require('node:assert/strict');
const ui=path.resolve(__dirname,'../crates/poem-gui/ui'),ts=require(path.join(ui,'node_modules/typescript'));
const compiled=ts.transpileModule(fs.readFileSync(path.join(ui,'src/stores/usePanelStore.ts'),'utf8'),{compilerOptions:{module:ts.ModuleKind.CommonJS,target:ts.ScriptTarget.ES2022}}).outputText;
const deferred=()=>{let resolve;const promise=new Promise(done=>{resolve=done;});return{promise,resolve};};
const tick=()=>new Promise(setImmediate);
function fixture(){
 const messages=deferred(),backend=deferred(),calls=[];
 const session={switchSessionBackend:id=>{calls.push({backend:id});return backend.promise;},rememberSession:value=>calls.push({remember:value}),setCurrentSessionById:id=>calls.push({current:id})};
 const deps={zustand:require(path.join(ui,'node_modules/zustand')),'../i18n':{translateCurrent:key=>key},
  '../utils/sessionSelection':{nextSessionSelectionRevision:async()=>1,isCurrentSessionSelection:()=>true,isSessionSelectionSuperseded:()=>false},
  '../utils/processTiming':{stampProcessStatus:value=>value},
  '@tauri-apps/api/core':{invoke:(name,args)=>{calls.push({name,args});if(name==='get_session_messages_by_id')return messages.promise;throw Error('Unexpected native command '+name);}},
  './useSessionStore':{useSessionStore:{getState:()=>session}},
  './useMessageStore':{useMessageStore:{getState:()=>({messages:[],isQuerying:false,replaceMessagesRaw(){}}),setState(){}}},
 };
 const mod={exports:{}};vm.runInNewContext(compiled,{exports:mod.exports,module:mod,require:name=>{assert(name in deps,name);return deps[name];},Map,Set,Date,console});
 return{store:mod.exports.usePanelStore,messages,backend,calls};
}
(async()=>{
 const loading=fixture();let active=true;const guard=()=>{if(!active)throw Error('Plugin request detached');};
 const work=loading.store.getState().openSession('target',guard);await tick();assert.equal(loading.calls[0].name,'get_session_messages_by_id');
 active=false;loading.messages.resolve([]);await assert.rejects(work,/detached/);
 assert(!loading.calls.some(call=>call.name==='switch_session'),'cancel during load must precede backend selection');
 assert.equal(loading.store.getState().panels.length,1,'cancel removes only the new placeholder');assert.equal(loading.store.getState().activePanelId,'panel-1');
 const existing=fixture();active=true;const initial=existing.store.getState().panels[0];
 existing.store.setState({panels:[initial,{...initial,id:'target-panel',sessionId:'target'}]});
 const select=existing.store.getState().openSession('target',guard);await tick();assert.equal(existing.calls.find(call=>'backend' in call).backend,'target');
 active=false;existing.backend.resolve(1);await assert.rejects(select,/detached/);assert.equal(existing.store.getState().activePanelId,'panel-1','cancelled completion must not commit a stale layout');
 console.log('PASS: actual panel store stops cancelled loads before backend switch and suppresses stale layout commit after backend completion');
})().catch(error=>{console.error(error);process.exitCode=1;});
