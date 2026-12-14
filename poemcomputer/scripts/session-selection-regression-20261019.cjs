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
  let clock=0, current=null, created=0, messages=[], panel;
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
    '../i18n':{translateCurrent:key=>key},
    './usePanelStore':{usePanelStore:{getState:()=>panel.getState()}},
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
  panel=load('stores/usePanelStore.ts').usePanelStore;
  panel.setState({panels:[{id:'p',sessionId:'A',messages:[],isQuerying:false,detached:false},{id:'q',sessionId:'B',messages:[],isQuerying:false,detached:false}],activePanelId:'p'});
  return {session,panel,blocks,calls,errors,load,selection:modules['../utils/sessionSelection'],current:()=>current,messages:()=>messages};
}
const results=[];
async function test(name,run){await run();results.push({name,passed:true});}
(async()=>{
 await test('slow active panel read cannot replace a newly created session',async()=>{
  const f=fixture(),block=defer();f.blocks.set('A',block.promise);
  const old=f.panel.getState().setPanelSession('p','A');await tick();
  const created=await f.session.getState().createSession();block.resolve();await old;
  assert.equal(f.session.getState().currentSession.id,created.id);assert.equal(f.messages().length,0);assert.equal(f.panel.getState().panels[0].messages.length,0);
 });
 await test('existing tab activation synchronizes backend and invalidates slow session-store switch',async()=>{
  const f=fixture(),block=defer();f.blocks.set('A',block.promise);
  const old=f.session.getState().switchSession('A');await tick();
  f.panel.getState().activatePanel('q');await tick();block.resolve();await old;
  assert.equal(f.current(),'B');assert.equal(f.session.getState().currentSession.id,'B');
 });
 await test('startup session list cannot steal selection after new conversation',async()=>{
  const f=fixture(),block=defer();f.blocks.set('list',block.promise);
  const old=f.session.getState().loadSessions();await tick();const created=await f.session.getState().createSession();block.resolve();await old;
  assert.equal(f.current(),created.id);assert.equal(f.session.getState().currentSession.id,created.id);assert.equal(f.messages().length,0);assert.equal(f.session.getState().loading,false);
 });
 await test('late create completion does not bind or activate an obsolete panel',async()=>{
  const f=fixture(),block=defer();f.blocks.set('create',block.promise);
  const old=f.panel.getState().createSessionAndBindPanel();await tick();f.panel.getState().activatePanel('q');await tick();block.resolve();await old;
  assert.equal(f.current(),'B');assert.equal(f.session.getState().currentSession.id,'B');assert.equal(f.panel.getState().activePanelId,'q');assert.equal(f.panel.getState().panels.length,2);
 });
 await test('reservation response order and module reload do not reset backend sequence',async()=>{
  const f=fixture(),block=defer();f.blocks.set('reservation',block.promise);
  const old=f.selection.nextSessionSelectionRevision();const latest=await f.selection.nextSessionSelectionRevision();
  block.resolve();const stale=await old;assert(stale<latest);assert(!f.selection.isCurrentSessionSelection(stale));assert(f.selection.isCurrentSessionSelection(latest));
  const reloaded=f.load('utils/sessionSelection.ts');const next=await reloaded.nextSessionSelectionRevision();assert(next>latest);
 });
 await test('blank panel clears backend selection and blocks an old pending switch',async()=>{
  const f=fixture(),block=defer();f.blocks.set('A',block.promise);
  const old=f.session.getState().switchSession('A');await tick();
  f.panel.setState({panels:[...f.panel.getState().panels,{id:'blank',sessionId:null,messages:[],isQuerying:false,detached:false}]});
  f.panel.getState().activatePanel('blank');await tick();block.resolve();await old;
  assert.equal(f.current(),null);assert.equal(f.session.getState().currentSession,null);assert.equal(f.messages().length,0);
 });
 console.log(JSON.stringify({boundary:'actual production TS utility and both stores; mocked logical IPC backend',results},null,2));
})().catch(error=>{console.error(error);process.exitCode=1;});

