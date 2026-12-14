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
  let clock=0, current=null, created=0, messages=[];
  const blocks=new Map(), calls=[], errors=[];
  const sessions = ['A','B'].map(id=>({id,title:id,message_count:1,status:'active'}));
  const invoke = async (command,args={}) => {
    calls.push({command,args});
    if(command==='begin_session_selection') {
      const ticket=++clock; const block=blocks.get('reservation'); blocks.delete('reservation');
      if(block) await block; return ticket;
    }
    if(command==='list_sessions') {if(blocks.has('list'))await blocks.get('list');return sessions;}
    if(command==='switch_session') {
      if(blocks.has('fail-'+args.sessionId)) throw new Error('fixture switch IO failure');
      if(args.selectionRevision!==clock) throw {code:'gui.session.selectionSuperseded'};
      current=args.sessionId;return sessions.find(s=>s.id===current)||{id:current};
    }
    if(command==='clear_session_selection') {if(args.selectionRevision===clock)current=null;return true;}
    if(command==='get_session_messages_by_id') {
      if(blocks.has(args.sessionId))await blocks.get(args.sessionId);
      return [{id:args.sessionId+'-message',content:args.sessionId}];
    }
    if(command==='create_session') {
      const session={id:'new-'+(++created),title:'new',message_count:0,status:'active'};
      if(blocks.has('create'))await blocks.get('create');
      if(args.selectionRevision===clock)current=session.id;
      return session;
    }
    if(command==='flush_session') return;
    throw new Error(command);
  };
  const message = {getState:()=>({messages,isQuerying:false,setMessages:value=>messages=value,replaceMessagesRaw:value=>messages=value}),setState() {}};
  const modules = {
    zustand:req('zustand'),'@tauri-apps/api/core':{invoke},
    './useMessageStore':{useMessageStore:message},
    '../utils/errors':{formatInvokeError:JSON.stringify},'../utils/toast':{showError:error=>errors.push(error)},
  };
  function load(relative) {
    const output={};const code=ts.transpileModule(fs.readFileSync(path.join(ui,'src',relative),'utf8'),{compilerOptions:{module:ts.ModuleKind.CommonJS,target:ts.ScriptTarget.ES2022}}).outputText;
    vm.runInNewContext(code,{exports:output,require:name=>{if(!(name in modules))throw Error(name);return modules[name];},console:{info(){},error(){},warn(){}},Promise,Date,setTimeout,clearTimeout,queueMicrotask});return output;
  }
  modules['../utils/sessionSelection']=load('utils/sessionSelection.ts');
  modules['../utils/processTiming']=load('utils/processTiming.ts');
  modules['./useSessionStore']=load('stores/useSessionStore.ts');
  const session=modules['./useSessionStore'].useSessionStore;
  session.setState({sessions,currentSession:sessions[0]});
  const panel=load('stores/usePanelStore.ts').usePanelStore;
  panel.setState({panels:[{id:'p',sessionId:'A',messages:[],isQuerying:false,detached:false},{id:'q',sessionId:'B',messages:[],isQuerying:false,detached:false}],activePanelId:'p'});
  return {session,panel,blocks,calls,errors,load,selection:modules['../utils/sessionSelection'],current:()=>current,messages:()=>messages};
}
const results=[];
async function defect(id,name,run){results.push({id,name,defectReproduced:true,evidence:await run()});}
(async()=>{
 await defect('S14','failed backend tab activation leaves optimistic frontend selection in another session',async()=>{
  const f=fixture();await f.session.getState().switchSession('A');f.blocks.set('fail-B',true);
  f.panel.getState().activatePanel('q');await tick();
  assert.equal(f.current(),'A');assert.equal(f.session.getState().currentSession.id,'B');assert.equal(f.panel.getState().activePanelId,'q');assert(f.errors.length>0);
  return {backend:'A',frontend:'B',errorToast:true,rollback:false};
 });
 await defect('S15','dropping the active panel changes activePanelId but preserves old session and messages',async()=>{
  const f=fixture();await f.session.getState().switchSession('A');
  f.panel.getState().dropPanel('p');await tick();
  assert.equal(f.panel.getState().activePanelId,'q');assert.equal(f.session.getState().currentSession.id,'A');assert.equal(f.messages()[0].content,'A');
  return {visibleActivePanelSession:'B',globalCurrentSession:'A',globalMessages:'A',backend:f.current()};
 });
 console.log(JSON.stringify({boundary:'actual production selection utility and both stores; isolated IPC',results},null,2));
})().catch(error=>{console.error(error);process.exitCode=1});

