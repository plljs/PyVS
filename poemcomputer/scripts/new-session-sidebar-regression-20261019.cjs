// Actual production selection utility, session store and panel store with isolated IPC.
const fs = require('node:fs');
const path = require('node:path');
const vm = require('node:vm');
const assert = require('node:assert/strict');
const { createRequire } = require('node:module');
const root = path.resolve(__dirname, '..');
const ui = path.join(root, 'crates/poem-gui/ui');
const req = createRequire(path.join(ui, 'package.json'));
const ts = req('typescript');
const defer = () => { let resolve; const promise = new Promise(r => resolve = r); return {promise, resolve}; };
const tick = async () => { for (let i=0;i<30;i++) await Promise.resolve(); };
function fixture() {
  let clock=0, current=null, created=0, messages=[], isQuerying=false;
  const blocks=new Map(), calls=[], errors=[];
  let sessions = ['A','B'].map(id=>({id,title:id,message_count:1,status:'active'}));
  const invoke = async (command,args={}) => {
    calls.push({command,args});
    if(command==='begin_session_selection') {
      const ticket=++clock; const block=blocks.get('reservation'); blocks.delete('reservation');
      if(block) await block; return ticket;
    }
    if(command==='list_sessions') {const snapshot=sessions.map(s=>({...s}));if(blocks.has('list'))await blocks.get('list');return snapshot;}
    if(command==='delete_session') {sessions=sessions.filter(s=>s.id!==args.sessionId);if(current===args.sessionId)current=null;return;}
    if(command==='switch_session') {
      if(blocks.has('fail-'+args.sessionId)) throw new Error('fixture switch IO failure');
      if(args.selectionRevision!==clock) throw {code:'gui.session.selectionSuperseded'};
      current=args.sessionId;return sessions.find(s=>s.id===current)||{id:current};
    }
    if(command==='clear_session_selection') {if(args.selectionRevision===clock)current=null;return true;}
    if(command==='get_session_messages_by_id') {
      if(blocks.has('read-fail-'+args.sessionId)) throw new Error('fixture read failure');
      if(blocks.has(args.sessionId))await blocks.get(args.sessionId);
      return [{id:args.sessionId+'-message',content:args.sessionId}];
    }
    if(command==='create_session') {
      const session={id:'new-'+(++created),title:'new',message_count:0,status:'active'};
      if(blocks.has('create'))await blocks.get('create');
      if(args.selectionRevision===clock)current=session.id;
      sessions.push(session);return session;
    }
    if(command==='set_session_working_directory') {const result={...sessions.find(s=>s.id===args.sessionId),working_directory:args.workingDirectory};if(blocks.has(args.workingDirectory))await blocks.get(args.workingDirectory);return result;}
    if(command==='flush_session') return;
    throw new Error(command);
  };
  const message = {getState:()=>({messages,isQuerying,setMessages:value=>messages=value,replaceMessagesRaw:value=>messages=value,startQuery:()=>isQuerying=true,endQuery:()=>isQuerying=false,addMessage:value=>messages.push(value),setMessageStatus:(id,status)=>{const message=messages.find(m=>m.id===id);if(message)message.status=status;}}),setState(value) {if(value.isQuerying!==undefined)isQuerying=value.isQuerying;}};
  const modules = {
    zustand:req('zustand'),'@tauri-apps/api/core':{invoke},
    './useMessageStore':{useMessageStore:message},
    '../utils/errors':{formatInvokeError:JSON.stringify},'../utils/toast':{showError:error=>errors.push(error)},
  };
  const moduleCache = new Map();
  function load(relative) {
    if (moduleCache.has(relative)) return moduleCache.get(relative);
    const output={};moduleCache.set(relative,output);const code=ts.transpileModule(fs.readFileSync(path.join(ui,'src',relative),'utf8')+(relative==='hooks/usePanelStreaming.ts'?'\nexport {handleQueryEvent};':''),{compilerOptions:{module:ts.ModuleKind.CommonJS,target:ts.ScriptTarget.ES2022}}).outputText;
    vm.runInNewContext(code,{exports:output,require:name=>{if(name==='./usePanelStore'||name==='./useSessionStore')return load('stores/'+name.slice(2)+'.ts');if(!(name in modules))throw Error(name);return modules[name];},console:{info(){},error(){},warn(){}},crypto:require('node:crypto').webcrypto,Promise,Date,setTimeout,clearTimeout,queueMicrotask});return output;
  }
  modules['../utils/sessionSelection']=load('utils/sessionSelection.ts');
  modules['../utils/processTiming']=load('utils/processTiming.ts');
  modules['./useSessionStore']=load('stores/useSessionStore.ts');
  const session=modules['./useSessionStore'].useSessionStore;
  session.setState({sessions:sessions.map(item=>({...item})),currentSession:{...sessions[0]}});
  const panelModule=load('stores/usePanelStore.ts');modules['./usePanelStore']=panelModule;const panel=panelModule.usePanelStore;
  panel.setState({panels:[{id:'p',sessionId:'A',messages:[],isQuerying:false,detached:false},{id:'q',sessionId:'B',messages:[],isQuerying:false,detached:false}],activePanelId:'p'});
  modules['../stores/useSessionStore']=modules['./useSessionStore'];
  modules['../stores/usePanelStore']=panelModule;
  modules['../utils/toolValues']={parseToolValue:JSON.parse};
  for(const name of ['react','@tauri-apps/api/event','../stores/useUIStore','../stores/usePermissionStore','../stores/useUsageStore','../stores/useConfigStore','../i18n']) modules[name]={};
  const hook=load('hooks/usePanelStreaming.ts');
  const streams=new Map();
  const event=(type,id)=>hook.handleQueryEvent({type,sessionId:id},key=>{if(!streams.has(key))streams.set(key,{currentMessageId:null,queuedText:'',flushTimer:null,completeAfterFlush:false,routeToThinking:false,toolNamesById:{}});return streams.get(key);},'en');
  return {session,panel,blocks,calls,errors,load,event,setQuerying:value=>isQuerying=value,persist:(id,title)=>{const item=sessions.find(s=>s.id===id);Object.assign(item,{message_count:2,title});},setMessages:value=>messages=value,selection:modules['../utils/sessionSelection'],current:()=>current,messages:()=>messages};
}



(async()=>{const results=[];
 {const f=fixture();await f.panel.getState().createSessionAndBindPanel();const id=f.session.getState().currentSession.id;assert(!f.session.getState().sessions.some(s=>s.id===id));f.setMessages([{id:'user',role:'user',content:'first question',status:'complete'},{id:'assistant',role:'assistant',content:'partial',status:'streaming'}]);f.persist(id,'first question');f.setQuerying(true);const before=f.messages();f.event('started',id);await f.session.getState().refreshSessions();assert(f.session.getState().sessions.some(s=>s.id===id&&s.message_count===2&&s.title==='first question'));assert.equal(f.messages(),before);assert.equal(f.messages()[1].content,'partial');assert.equal(f.session.getState().currentSession.id,id);results.push({name:'new panel first persisted message appears during streaming without replacing messages',passed:true});}
 {const f=fixture();const id=await f.panel.getState().createSessionAndBindPanel();const wait=defer();f.blocks.set('list',wait.promise);const old=f.session.getState().refreshSessions();await tick();f.persist(id,'new title');f.event('started',id);f.blocks.delete('list');wait.resolve();await old;assert(f.session.getState().sessions.some(s=>s.id===id&&s.message_count===2));assert.equal(f.calls.filter(c=>c.command==='list_sessions').length,2);results.push({name:'started refresh queued behind stale empty list is replayed',passed:true});}
 {const f=fixture();f.setQuerying(true);f.persist('B','background title');f.panel.setState({panels:f.panel.getState().panels.filter(p=>p.sessionId!=='B')});const before=f.calls.length;f.event('started','B');await tick();assert(f.calls.slice(before).some(c=>c.command==='list_sessions'));assert(f.session.getState().sessions.some(s=>s.title==='background title'));results.push({name:'background or closed panel event still refreshes sidebar metadata',passed:true});}
 console.log(JSON.stringify({boundary:'actual session/panel stores and production query event handler; mock IPC persistence and no real model calls',results},null,2));
})().catch(e=>{console.error(e);process.exitCode=1});
