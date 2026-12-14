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
  let sessions = ['A','B'].map(id=>({id,title:id,message_count:1,status:'active'}));
  const invoke = async (command,args={}) => {
    calls.push({command,args});
    if(command==='begin_session_selection') {
      const ticket=++clock; const block=blocks.get('reservation'); blocks.delete('reservation');
      if(block) await block; return ticket;
    }
    if(command==='list_sessions') {const snapshot=sessions.slice();if(blocks.has('list'))await blocks.get('list');return snapshot;}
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
      return session;
    }
    if(command==='set_session_working_directory') {const result={...sessions.find(s=>s.id===args.sessionId),working_directory:args.workingDirectory};if(blocks.has(args.workingDirectory))await blocks.get(args.workingDirectory);return result;}
    if(command==='flush_session') return;
    throw new Error(command);
  };
  const message = {getState:()=>({messages,isQuerying:false,setMessages:value=>messages=value,replaceMessagesRaw:value=>messages=value}),setState() {}};
  const modules = {
    zustand:req('zustand'),'@tauri-apps/api/core':{invoke},
    './useMessageStore':{useMessageStore:message},
    '../utils/errors':{formatInvokeError:JSON.stringify},'../utils/toast':{showError:error=>errors.push(error)},
  };
  const moduleCache = new Map();
  function load(relative) {
    if (moduleCache.has(relative)) return moduleCache.get(relative);
    const output={};moduleCache.set(relative,output);const code=ts.transpileModule(fs.readFileSync(path.join(ui,'src',relative),'utf8'),{compilerOptions:{module:ts.ModuleKind.CommonJS,target:ts.ScriptTarget.ES2022}}).outputText;
    vm.runInNewContext(code,{exports:output,require:name=>{if(name==='./usePanelStore'||name==='./useSessionStore')return load('stores/'+name.slice(2)+'.ts');if(!(name in modules))throw Error(name);return modules[name];},console:{info(){},error(){},warn(){}},Promise,Date,setTimeout,clearTimeout,queueMicrotask});return output;
  }
  modules['../utils/sessionSelection']=load('utils/sessionSelection.ts');
  modules['../utils/processTiming']=load('utils/processTiming.ts');
  modules['./useSessionStore']=load('stores/useSessionStore.ts');
  const session=modules['./useSessionStore'].useSessionStore;
  session.setState({sessions,currentSession:sessions[0]});
  const panelModule=load('stores/usePanelStore.ts');modules['./usePanelStore']=panelModule;const panel=panelModule.usePanelStore;
  panel.setState({panels:[{id:'p',sessionId:'A',messages:[],isQuerying:false,detached:false},{id:'q',sessionId:'B',messages:[],isQuerying:false,detached:false}],activePanelId:'p'});
  return {session,panel,blocks,calls,errors,load,selection:modules['../utils/sessionSelection'],current:()=>current,messages:()=>messages};
}


(async()=>{const results=[];
 {const f=fixture();await f.session.getState().switchSession('A');f.blocks.set('fail-B',true);await f.session.getState().deleteSession('A');assert(!f.session.getState().sessions.some(s=>s.id==='A'));assert.equal(f.session.getState().currentSession,null);assert.equal(f.current(),null);results.push({id:'U01',observed:{deletedStillVisible:false,frontend:null,backend:null}});}
 {const f=fixture();await f.session.getState().switchSession('A');await f.session.getState().deleteSession('A');assert.equal(f.session.getState().currentSession.id,'B');assert.equal(f.panel.getState().getActivePanel().sessionId,'B');assert(!f.panel.getState().panels.some(p=>p.sessionId==='A'));const count=f.calls.length;await f.session.getState().invalidateDeletedSession('A');assert.equal(f.calls.length,count);results.push({id:'U02',observed:{current:'B',activePanel:'B',deletedPanelStillCached:false}});}
 {const f=fixture();const wait=defer();f.blocks.set('old',wait.promise);const old=f.session.getState().setSessionWorkingDirectory('A','old');await tick();const newer=f.session.getState().setSessionWorkingDirectory('A','new');await tick();assert.equal(f.calls.filter(c=>c.command==='set_session_working_directory').length,1);wait.resolve();await old;await newer;assert.equal(f.session.getState().currentSession.working_directory,'new');results.push({id:'U03',observed:{latestRequested:'new',visible:'new'}});}
 console.log(JSON.stringify({boundary:'actual production stores; isolated IPC and ordered response delivery; positive repair regressions',results},null,2));})().catch(e=>{console.error(e);process.exitCode=1});
