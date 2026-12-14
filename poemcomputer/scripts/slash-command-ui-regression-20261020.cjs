const fs=require('node:fs'),path=require('node:path'),vm=require('node:vm'),assert=require('node:assert/strict');
const ui=path.resolve(__dirname,'../crates/poem-gui/ui'),ts=require(path.join(ui,'node_modules/typescript'));
function load(file,deps){const m={exports:{}};vm.runInNewContext(ts.transpileModule(fs.readFileSync(path.join(ui,'src',file),'utf8'),{compilerOptions:{module:ts.ModuleKind.CommonJS,jsx:ts.JsxEmit.ReactJSX,target:ts.ScriptTarget.ES2022}}).outputText,{module:m,exports:m.exports,require:n=>deps[n]||{},console,setTimeout,clearTimeout});return m.exports;}
async function composerScenario(changeSession){
  const states=[],refs=[];let cursor=0,refCursor=0,current=null,created=0,executed=0,release;
  const sent=[],toasts=[];const el=(type,props)=>({type,props});
  const sessions=Object.assign(()=>({currentSession:current}),{getState:()=>({currentSession:current,refreshSessions:async()=>{},updateTitle:async()=>{}})});
  const config={language:'zh',agents:[]};
  const message=Object.assign(()=>({sendMessage:async text=>sent.push({text,session:current?.id}),isQuerying:false,cancelQuery(){}}),{getState:()=>({loadMessages:async()=>{}})});
  const deps={react:{useState:init=>{const i=cursor++;if(!(i in states))states[i]=init;return[states[i],v=>states[i]=typeof v==='function'?v(states[i]):v]},useRef:init=>{const i=refCursor++;return refs[i]??=( {current:init})},useMemo:f=>f(),useEffect(){}},'react/jsx-runtime':{jsx:el,jsxs:el,Fragment:'fragment'},
    '../../stores/useSessionStore':{useSessionStore:sessions},'../../stores/useMessageStore':{useMessageStore:message},'../../stores/useConfigStore':{useConfigStore:Object.assign(()=>({config}),{getState:()=>({config,loadConfig:async()=>{}})})},
    '../../stores/usePanelStore':{usePanelStore:{getState:()=>({createSessionAndBindPanel:async()=>{created++;current={id:'created-session'};return current.id},openSession:async()=>{}})}},
    '../../stores/useUIStore':{useUIStore:selector=>selector({addToast:t=>toasts.push(t)})},'../../i18n':{useI18n:()=>({t:k=>k}),translate:(_l,k)=>k},'../../utils/errors':{formatInvokeError:String},'../../utils/agentCatalog':{buildAgentCatalog:()=>[]},
    '../../commands/slashCommands':{refreshSlashCommandCatalog:async()=>{},matchSlashCommands:()=>[],resolveSlashCommand:text=>({command:{id:'plan'},args:text.slice(6)}),executeLocalSlashCommand:async()=>false},
    '@tauri-apps/api/core':{invoke:async(name,args)=>{assert.equal(name,'execute_gui_slash_command');assert.equal(args.sessionId,'created-session');executed++;return new Promise(resolve=>release=()=>resolve({followUpPrompt:'investigate task',refreshMessages:true}))}}};
  const Composer=load('components/input/InputComposer.tsx',deps).InputComposer;
  function render(){cursor=0;refCursor=0;return Composer({});}
  function find(n,test){if(!n||typeof n!=='object')return;if(test(n))return n;for(const child of [n.props?.children].flat(Infinity)){const hit=find(child,test);if(hit)return hit;}}
  find(render(),n=>n.type==='textarea').props.onChange({target:{value:'/plan investigate task'}});
  const tree=render(),submit=find(tree,n=>n.type==='button'&&typeof n.props.onClick==='function'&&n.props.onClick.name==='handleSubmit');assert.ok(submit);
  const first=submit.props.onClick(),second=submit.props.onClick();await second;
  for(let i=0;i<10&&!release;i++)await Promise.resolve();
  assert.equal(created,1);assert.equal(executed,1);
  if(changeSession){current={id:'other-session'};find(render(),n=>n.type==='textarea').props.onChange({target:{value:'new draft'}});}
  release();await first;
  if(changeSession){assert.equal(sent.length,0);assert.equal(states[0],'new draft');assert.ok(toasts.some(t=>t.type==='warning'));}
  else{assert.deepEqual(sent,[{text:'investigate task',session:'created-session'}]);assert.equal(states[0],'');}
}
async function catalogScenario(){
  const pending=[];const c=load('commands/slashCommands.ts',{'@tauri-apps/api/core':{invoke:()=>new Promise(resolve=>pending.push(resolve))}});
  const first=c.refreshSlashCommandCatalog('old'),second=c.refreshSlashCommandCatalog('new');
  pending[1]([{name:'goal',description:'new catalog',aliases:[]},{name:'settings',description:'settings',aliases:[]}]);await second;
  pending[0]([{name:'obsolete',description:'stale',aliases:[]}]);await first;
  assert.ok(c.resolveSlashCommand('/goal status'));assert.equal(c.resolveSlashCommand('/obsolete'),null);
  assert.equal(c.TUI_SLASH_COMMANDS.filter(x=>x.id==='settings').length,1);
}
async function settingsScenario(){
  const tabs=[],toasts=[];
  const c=load('commands/slashCommands.ts',{'../stores/useUIStore':{useUIStore:{getState:()=>({openSettings:tab=>tabs.push(tab),addToast:t=>toasts.push(t)})}}});
  assert.equal(await c.executeLocalSlashCommand({id:'settings'},'api'),true);
  assert.equal(await c.executeLocalSlashCommand({id:'settings'},'unknown'),true);
  assert.equal(tabs.join(','),'api');assert.equal(toasts.length,1);
}
(async()=>{await composerScenario(false);await composerScenario(true);await catalogScenario();await settingsScenario();console.log('PASS homepage slash session creation, duplicate-submit exclusion, original-session continuation, draft preservation, catalog ordering and settings arguments');})().catch(e=>{console.error(e);process.exitCode=1});
