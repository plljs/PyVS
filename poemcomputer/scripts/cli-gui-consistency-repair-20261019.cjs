// Read the actual production store; all backend operations below are isolated mocks.
const fs = require('node:fs');
const path = require('node:path');
const vm = require('node:vm');
const assert = require('node:assert/strict');
const { createRequire } = require('node:module');
const root = path.resolve(__dirname, '..');
const uiRequire = createRequire(path.join(root, 'crates/poem-gui/ui/package.json'));
const ts = uiRequire('typescript');
const code = ts.transpileModule(fs.readFileSync(path.join(root, 'crates/poem-gui/ui/src/stores/useConfigStore.ts'), 'utf8'), {
  compilerOptions: { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2022 },
}).outputText;
const clone = value => structuredClone(value);
function merge(base, patch) {
 if (!patch || typeof patch !== 'object' || Array.isArray(patch)) return clone(patch);
 const out = base && typeof base === 'object' ? clone(base) : {};
 for (const [key, value] of Object.entries(patch)) out[key] = merge(out[key], value);
 return out;
}
const defaults = () => ({
  api_key: 'fixture', base_url: 'https://example.invalid', provider: 'openai', model: 'fixture',
  theme: 'dark', language: 'zh-CN', working_directory: 'D:/fixture/A', max_tokens: 8192,
  permission_rules: [], skills: [], agents: [], sandbox: {}, runtime_preferences: {},
  attachment_access_restricted: true, auto_persist_always_allow_terminal_commands: true,
  memory_mode: 'memos', memory_scheduler: { enabled: false, top_k: 5, capacity: 30, retention: 5, retrieval_interval: 300 },
});
function setup(options = {}) {
  let disk = defaults();
  const calls = [];
  const state = { readFailure: false, failAfterSave: false, workspace: 'D:/fixture/A', ...options };
  const exported = {};
  const invoke = async (command, args) => {
    calls.push({ command, args: clone(args) });
    if (command === 'get_settings_config') {
      if (state.readFailure) throw new Error('fixture read-back failure');
      return { config: clone(disk), workspace: state.workspace, sources: state.sources || ['fixture-user.json'] };
    }
    if (command === 'get_runtime_projection' && state.blockProjection) { const block = state.blockProjection; state.blockProjection = null; await block; }
    if (command === 'get_runtime_projection') return { skills: [], permission_rules: state.projectionFailure ? [] : disk.permission_rules, agents: [], diagnostics: state.projectionFailure ? ['fixture projection failure'] : [] };
    if (command === 'has_workspace_config') return state.workspace;
    if (command === 'patch_settings') {
      if (state.blockSave) await state.blockSave;
      disk = merge(disk, args.updates);
      if (state.failAfterSave) state.readFailure = true;
      return {path:'fixture-settings.json',application:'next_query'};
    }
    throw new Error(`unexpected command ${command}`);
  };
  const mocks = {
    zustand: uiRequire('zustand'), '@tauri-apps/api/core': { invoke },
    '../utils/appearance': { applyAppearance() {} }, '../utils/theme': { applyTheme() {} },
    '../utils/toast': { showError() {}, showWarning() {} }, '../utils/errors': { formatInvokeError: String },
  };
  vm.runInNewContext(code, { exports: exported, require: name => {
    if (!(name in mocks)) throw new Error(`unexpected import ${name}`);
    return mocks[name];
  }, console: { info() {}, error() {} }, Promise, Set });
  return { store: exported.useConfigStore, state, calls, disk: () => disk, setDisk: value => { disk = clone(value); } };
}

const results = [];
async function defect(id, name, run) { const evidence = await run(); results.push({id,name,passed:true,evidence}); }
(async () => {
 await defect('F09','older save read-back cannot overwrite newer workspace',async()=>{
   const h=setup(); await h.store.getState().loadConfig();
   let release; const wait=new Promise(resolve=>release=resolve); h.state.blockProjection=wait;
   const saving=h.store.getState().saveConfigPatch({theme:'light'});
   for(let i=0;i<20;i++)await Promise.resolve();
   h.state.workspace='D:/fixture/B'; h.setDisk({...h.disk(),working_directory:'D:/fixture/B',theme:'dark'});
   await h.store.getState().loadConfig(); assert.equal(h.store.getState().settingsWorkspace,'D:/fixture/B');
   release(); await saving;
   assert.equal(h.store.getState().settingsWorkspace,'D:/fixture/B');
   assert.equal(h.store.getState().config.theme,'dark');
   return {newestWorkspace:'D:/fixture/B',actualAfterOldSave:h.store.getState().settingsWorkspace};
 });
 await defect('F10','partial updateConfig preserves nested siblings',async()=>{
   const h=setup();h.setDisk({...h.disk(),runtime_preferences:{environment:'native',pythonPath:'D:/fixture/python.exe'}});await h.store.getState().loadConfig();
   h.store.getState().updateConfig({runtime_preferences:{nodePath:'D:/fixture/node.exe'}});
   assert.equal(h.store.getState().config.runtime_preferences.environment,'native');
   assert.equal(h.store.getState().config.runtime_preferences.pythonPath,'D:/fixture/python.exe');
   return {before:{environment:'native',pythonPath:'D:/fixture/python.exe'},after:h.store.getState().config.runtime_preferences};
 });
 await defect('F11','theme autosave leaves unrelated drafts uncommitted',async()=>{
   const h=setup();await h.store.getState().loadConfig();
   h.store.getState().updateConfig({runtime_preferences:{environment:'wsl'}});
   h.store.getState().updateConfig({theme:'light'});
   await h.store.getState().saveConfigPatch({theme:'light'});
   for (const relative of ['components/settings/GeneralSettings.tsx','components/layout/ProductRail.tsx','components/settings/LanguageSettings.tsx']) { const source=fs.readFileSync(path.join(root,'crates/poem-gui/ui/src',relative),'utf8'); assert(source.includes('saveConfigPatch')); }
   assert.equal(h.disk().runtime_preferences.environment,undefined);
   assert.equal(h.store.getState().config.runtime_preferences.environment,'wsl');
   return {themeActionAlsoPersisted:h.disk().runtime_preferences};
 });
 await defect('F16','single project source is identified without a user file',async()=>{
   const h=setup({sources:['D:/fixture/A/.poem/settings.json']});await h.store.getState().loadConfig();
   assert.equal(h.store.getState().hasWorkspaceConfig,true);
   return {sources:h.store.getState().settingsSources,hasWorkspaceConfig:true};
 });

 await defect('F20','concurrent session switches preserve the latest selection',async()=>{
   const exported={};let messages=[];let backendId='';let release;
   const blocked=new Promise(resolve=>release=resolve);
   const sessionCode=ts.transpileModule(fs.readFileSync(path.join(root,'crates/poem-gui/ui/src/stores/useSessionStore.ts'),'utf8'),{compilerOptions:{module:ts.ModuleKind.CommonJS,target:ts.ScriptTarget.ES2022}}).outputText;
   const mocks={'../utils/sessionSelection':{isSessionSelectionSuperseded:()=>false,isCurrentSessionSelection:()=>true,nextSessionSelectionRevision:()=>Date.now()*1000},zustand:uiRequire('zustand'),'@tauri-apps/api/core':{invoke:async(command,args)=>{
     if(command==='switch_session'){backendId=args.sessionId;return {id:args.sessionId};}
     if(command==='get_session_messages_by_id'){if(args.sessionId==='A')await blocked;return [{id:args.sessionId,content:args.sessionId}];}
     throw new Error(command);
   }},'./useMessageStore':{useMessageStore:{getState:()=>({isQuerying:false,setMessages:value=>messages=value})}},'../utils/errors':{formatInvokeError:String},'../utils/toast':{showError(){}}};
   vm.runInNewContext(sessionCode,{exports:exported,require:name=>mocks[name],console:{info(){},error(){},warn(){}},Promise});
   const store=exported.useSessionStore;
   const first=store.getState().switchSession('A');for(let i=0;i<10;i++)await Promise.resolve();
   await store.getState().switchSession('B');assert.equal(store.getState().currentSession.id,'B');
   release();await first;
   assert.equal(backendId,'B');assert.equal(store.getState().currentSession.id,'B');assert.equal(messages[0].content,'B');
   return {lastClicked:'B',backendId,frontendId:store.getState().currentSession.id};
 });
 console.log(JSON.stringify({productionModule:'crates/poem-gui/ui/src/stores/useConfigStore.ts',boundary:'actual production store with isolated Tauri mocks',results},null,2));
})().catch(e=>{console.error(e);process.exitCode=1});
