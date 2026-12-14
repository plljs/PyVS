const fs=require('node:fs'),path=require('node:path'),vm=require('node:vm'),assert=require('node:assert/strict');
const root=path.resolve(__dirname,'..'),ui=path.join(root,'crates/poem-gui/ui');
const ts=require(path.join(ui,'node_modules/typescript')),zustand=require(path.join(ui,'node_modules/zustand'));
const defer=()=>{let resolve,reject;const promise=new Promise((a,b)=>{resolve=a;reject=b});return {promise,resolve,reject}};
const tick=async()=>{for(let i=0;i<80;i++)await Promise.resolve()};
const sleep=ms=>new Promise(r=>setTimeout(r,ms));
function fixture(){
 const records=new Map(),calls=[],blocks=new Map(),runs=new Map(),warnings=[];let selection=0,current=null,counter=0,event;
 const modules={},cache=new Map();
 const meta=record=>({...record,messages:undefined,message_count:record.messages.length});
 const invoke=async(command,args={})=>{
  calls.push({command,args});
  if(command==='begin_session_selection')return ++selection;
  if(command==='create_session'){
   const id=`session-${++counter}`,record={id,title:args.title||'new',created_at:'2026-10-19',updated_at:'2026-10-19',status:'active',working_directory:args.workingDirectory||`/configured-work/${id}`,messages:[]};
   records.set(id,record);if(blocks.has('create'))await blocks.get('create').promise;
   if(args.selectionRevision===selection)current=id;
   return meta(record);
  }
  if(command==='list_sessions')return [...records.values()].map(meta);
  if(command==='get_session_messages_by_id'){
   const snapshot=records.get(args.sessionId)?.messages.map(m=>({...m}))||[];
   if(blocks.has('read'))await blocks.get('read').promise;
   return snapshot;
  }
  if(command==='switch_session'){if(args.selectionRevision===selection)current=args.sessionId;const result=meta(records.get(args.sessionId));if(blocks.has(`switch:${args.sessionId}`))await blocks.get(`switch:${args.sessionId}`).promise;return result;}
  if(command==='clear_session_selection'){current=null;return true;}
  if(command==='get_current_session')return current?meta(records.get(current)):null;
  if(command==='flush_session')return;
  if(command==='process_query'){
   const record=records.get(args.sessionId);record.title=args.prompt;
   record.messages.push({id:args.userMessageId,role:'user',content:args.prompt,status:'complete'}, {id:args.assistantMessageId,role:'assistant',content:'',status:'streaming'});
   const run=defer();runs.set(args.sessionId,run);event('started',args.sessionId);
   const answer=await run.promise;
   record.messages[record.messages.length-1]={id:args.assistantMessageId,role:'assistant',content:answer,status:'complete'};
   event('finished',args.sessionId);return answer;
  }
  throw Error(`Unexpected IPC ${command}`);
 };
 modules.zustand=zustand;modules['@tauri-apps/api/core']={invoke};
 modules['../utils/toast']={showInfo(){},showWarning:value=>warnings.push(value),showError:value=>warnings.push(value)};
 modules['../utils/errors']={formatInvokeError:e=>String(e?.message||e)};
 modules['../utils/theme']={applyTheme(){}};modules['../utils/appearance']={applyAppearance(){}};
 modules['../utils/todos']={todoItemsFromToolUse:()=>null};modules['../utils/toolValues']={toolValueRecords:()=>[],parseToolValue:JSON.parse};
 modules['../i18n']={translate:(_l,k)=>k};modules.react={};modules['@tauri-apps/api/event']={};
 modules['../stores/useUIStore']={useUIStore:{getState:()=>({})}};
 modules['../stores/usePermissionStore']={usePermissionStore:{getState:()=>({})}};
 modules['../stores/useUsageStore']={useUsageStore:{getState:()=>({})}};
 const config={useConfigStore:{getState:()=>({config:{language:'en',agents:[],working_directory:'/install',default_work_directory:'/configured-work'}})}};
 modules['./useConfigStore']=config;modules['../stores/useConfigStore']=config;
 const mappings={'./useMessageStore':'stores/useMessageStore.ts','./useSessionStore':'stores/useSessionStore.ts','./usePanelStore':'stores/usePanelStore.ts','../utils/sessionSelection':'utils/sessionSelection.ts','../utils/processTiming':'utils/processTiming.ts','../stores/useSessionStore':'stores/useSessionStore.ts','../stores/usePanelStore':'stores/usePanelStore.ts'};
 function load(file){
  if(cache.has(file))return cache.get(file);const output={};cache.set(file,output);
  const source=fs.readFileSync(path.join(ui,'src',file),'utf8')+(file==='hooks/usePanelStreaming.ts'?'\nexport {handleQueryEvent};':'');
  const code=ts.transpileModule(source,{compilerOptions:{module:ts.ModuleKind.CommonJS,target:ts.ScriptTarget.ES2022}}).outputText;
  vm.runInNewContext(code,{exports:output,require:name=>modules[name]||(mappings[name]?load(mappings[name]):(()=>{throw Error(name)})()),console:{info(){},debug(){},warn(){},error(){}},crypto:require('node:crypto').webcrypto,Date,Promise,setTimeout,clearTimeout,queueMicrotask,window:{setTimeout,clearTimeout}});return output;
 }
 const message=load('stores/useMessageStore.ts').useMessageStore,session=load('stores/useSessionStore.ts').useSessionStore,panel=load('stores/usePanelStore.ts').usePanelStore;
 const hook=load('hooks/usePanelStreaming.ts'),streams=new Map();
 event=(type,id,extra={})=>hook.handleQueryEvent({type,sessionId:id,...extra},key=>{if(!streams.has(key))streams.set(key,{currentMessageId:null,queuedText:'',flushTimer:null,completeAfterFlush:false,routeToThinking:false,toolNamesById:{}});return streams.get(key)},'en');
 return {message,session,panel,event,records,calls,blocks,runs,warnings,finish:(id,text)=>runs.get(id).resolve(text)};
}
(async()=>{const results=[];
 {const f=fixture();const send=f.message.getState().sendMessage('homepage question');await tick();const id=f.session.getState().currentSession.id;
  assert.equal(f.calls.filter(c=>c.command==='create_session').length,1);assert.equal(f.panel.getState().getActivePanel().sessionId,id);assert.equal(f.records.get(id).working_directory,`/configured-work/${id}`);
  assert.equal(f.calls.find(c=>c.command==='process_query').args.sessionId,id);await f.session.getState().refreshSessions();assert(f.session.getState().sessions.some(s=>s.id===id));
  f.event('content_delta',id,{delta:'answer A'});await sleep(25);assert.equal(f.message.getState().messages.at(-1).content,'answer A');f.finish(id,'answer A');await send;
  results.push('homepage send creates, binds, dispatches and lists the same session');}
 {const f=fixture();const send=f.message.getState().sendMessage('A question');await tick();const a=f.session.getState().currentSession.id;
  f.event('content_delta',a,{delta:'queued before switch'});
  const b=await f.panel.getState().createSessionAndBindPanel('B');assert.equal(f.session.getState().currentSession.id,b);await sleep(25);
  assert.equal(f.message.getState().messages.length,0);assert(f.panel.getState().findPanelBySessionId(a).messages.some(m=>m.content==='queued before switch'));
  f.event('content_delta',a,{delta:' plus background'});await f.panel.getState().openSession(a);await sleep(25);
  assert.equal(f.session.getState().currentSession.id,a);assert.equal(f.message.getState().messages.at(-1).content,'queued before switch plus background');assert.equal(f.message.getState().messages.at(-1).status,'streaming');
  await f.panel.getState().openSession(b);f.finish(a,'complete A');await send;
  assert.equal(f.message.getState().messages.length,0);assert.equal(f.panel.getState().findPanelBySessionId(a).messages.at(-1).status,'complete');
  await f.panel.getState().openSession(a);assert.equal(f.message.getState().messages.at(-1).content,'queued before switch plus background');
  results.push('queued deltas, live switching, empty-session metadata and background completion stay isolated');}
 {const f=fixture();await f.panel.getState().createSessionAndBindPanel('A');const a=f.session.getState().currentSession.id;const wait=defer();f.blocks.set('read',wait);const read=f.message.getState().loadMessages();await tick();const b=await f.panel.getState().createSessionAndBindPanel('B');f.message.getState().addMessage({id:'b-message',role:'user',content:'B retained',status:'complete'});wait.resolve();await read;
  assert.equal(f.session.getState().currentSession.id,b);assert.equal(f.message.getState().messages[0].content,'B retained');assert(f.calls.some(c=>c.command==='get_session_messages_by_id'&&c.args.sessionId===a));results.push('stale reload cannot overwrite the newly selected session');}
 {const f=fixture();const wait=defer();f.blocks.set('create',wait);const send=f.message.getState().sendMessage('only once');await tick();await f.message.getState().sendMessage('duplicate');wait.resolve();await tick();const id=f.session.getState().currentSession.id;assert.equal(f.calls.filter(c=>c.command==='create_session').length,1);assert.equal(f.calls.filter(c=>c.command==='process_query').length,1);f.finish(id,'done');await send;results.push('double send during creation dispatches one request');}
 {const f=fixture();const a=await f.panel.getState().createSessionAndBindPanel('A');
  f.records.set('C',{id:'C',title:'C',status:'active',messages:[]});const wait=defer();f.blocks.set('switch:C',wait);
  const opening=f.panel.getState().openSession('C');await tick();await f.panel.getState().openSession(a);wait.resolve();await opening;
  assert.equal(f.session.getState().currentSession.id,a);assert.equal(f.panel.getState().getActivePanel().sessionId,a);results.push('late switch completion cannot steal a newer selection');}
 {const f=fixture();const a=await f.panel.getState().createSessionAndBindPanel('A');const adapter=f.panel.getState().forEventSession(a);
  f.panel.getState().clearPanelsForSession(a);const b=await f.panel.getState().createSessionAndBindPanel('B');
  adapter.addMessage({id:'late-a',role:'assistant',content:'must not enter B',status:'streaming'});adapter.startQuery();
  assert.equal(f.panel.getState().getActivePanel().sessionId,b);assert.equal(f.message.getState().messages.length,0);assert.equal(f.message.getState().isQuerying,false);results.push('queued adapter for a rebound panel cannot update another session');}
 console.log(JSON.stringify({boundary:'actual message/session/panel stores and streaming event handler; isolated IPC and loop timing',passed:results},null,2));
})().catch(error=>{console.error(error);process.exitCode=1});
