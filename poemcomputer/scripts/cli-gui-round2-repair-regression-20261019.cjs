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


const results=[];
async function defect(id,name,run){results.push({id,name,passed:true,evidence:await run()});}
(async()=>{
 await defect('R05','save-all preserves the complete sandbox policy',async()=>{
  const h=setup();h.setDisk({...h.disk(),sandbox:{enabled:true,allowUnsandboxedCommands:false,network:{allowedDomains:['fixture.invalid']}}});await h.store.getState().loadConfig();
  h.store.getState().updateConfig({sandbox:{...h.store.getState().config.sandbox,enabled:false}});
  await h.store.getState().saveConfig(h.store.getState().config);
  const patch=h.calls.find(call=>call.command==='patch_settings').args.updates;
  assert.deepEqual(patch.sandbox,{enabled:false,allowUnsandboxedCommands:false,network:{allowedDomains:['fixture.invalid']}});
  return {submittedPolicy:patch.sandbox,missingUnchangedNetworkPolicy:false,backendSemantics:'sandbox replaces entire document'};
 });
 await defect('R06','same-workspace reload accepts authoritative committed read-back',async()=>{
  let release;const blockSave=new Promise(resolve=>release=resolve);const h=setup({blockSave});h.setDisk({...h.disk(),memory_cross_session:true});await h.store.getState().loadConfig();
  const saving=h.store.getState().saveConfigPatch({memory_cross_session:false});
  await h.store.getState().loadConfig();release();await saving;
  assert.equal(h.disk().memory_cross_session,false);assert.equal(h.store.getState().config.memory_cross_session,false);
  return {disk:false,visible:false,saveResolvedSuccessfully:true};
 });
 await defect('R07','new conversation invalidates pending old session switch',async()=>{
  const exported={};let messages=[];let release;const block=new Promise(resolve=>release=resolve);
  const source=ts.transpileModule(fs.readFileSync(path.join(root,'crates/poem-gui/ui/src/stores/useSessionStore.ts'),'utf8'),{compilerOptions:{module:ts.ModuleKind.CommonJS,target:ts.ScriptTarget.ES2022}}).outputText;
  const mocks={'../utils/sessionSelection':{isSessionSelectionSuperseded:()=>false,isCurrentSessionSelection:()=>true,nextSessionSelectionRevision:()=>Date.now()*1000},zustand:uiRequire('zustand'),'@tauri-apps/api/core':{invoke:async(command,args)=>{
   if(command==='switch_session')return {id:args.sessionId};
   if(command==='get_session_messages_by_id'){await block;return [{content:'old-A'}];}
   if(command==='create_session')return {id:'new-C',message_count:0,status:'active'};
   throw Error(command);
  }},'./useMessageStore':{useMessageStore:{getState:()=>({setMessages:value=>messages=value})}},'../utils/errors':{formatInvokeError:String},'../utils/toast':{showError(){}}};
  vm.runInNewContext(source,{exports:exported,require:name=>mocks[name],console:{info(){},error(){}},Promise});
  const store=exported.useSessionStore;const old=store.getState().switchSession('old-A');for(let i=0;i<8;i++)await Promise.resolve();
  await store.getState().createSession();assert.equal(store.getState().currentSession.id,'new-C');release();await old;
  assert.equal(store.getState().currentSession.id,'new-C');assert.equal(messages.length,0);
  return {newlyCreated:'new-C',actualSelection:store.getState().currentSession.id,messages};
 });
 await defect('R05-new-edit','sandbox edits made during persistence retain a complete dirty draft',async()=>{
  let release;const blockSave=new Promise(resolve=>release=resolve);const h=setup({blockSave});
  h.setDisk({...h.disk(),sandbox:{enabled:true,network:{allowedDomains:['first.invalid']}}});await h.store.getState().loadConfig();
  h.store.getState().updateConfig({sandbox:{enabled:false,network:{allowedDomains:['first.invalid']}}});
  const saving=h.store.getState().saveConfig(h.store.getState().config);for(let i=0;i<5;i++)await Promise.resolve();
  h.store.getState().updateConfig({sandbox:{enabled:false,network:{allowedDomains:['later.invalid']}}});
  release();await saving;assert.equal(h.store.getState().dirty,true);assert.deepEqual(h.store.getState().config.sandbox.network.allowedDomains,['later.invalid']);
  await h.store.getState().saveConfig(h.store.getState().config);assert.equal(h.store.getState().dirty,false);
  const patches=h.calls.filter(call=>call.command==='patch_settings').map(call=>call.args.updates.sandbox);
  assert.deepEqual(patches[1],{enabled:false,network:{allowedDomains:['later.invalid']}});return {completeDraftRetained:true};
 });
 await defect('R06-old-read','a read started before the commit cannot overwrite the authoritative read-back',async()=>{
  const h=setup();h.setDisk({...h.disk(),memory_cross_session:true});await h.store.getState().loadConfig();
  let release;h.state.blockProjection=new Promise(resolve=>release=resolve);
  const staleRead=h.store.getState().loadConfig();for(let i=0;i<5;i++)await Promise.resolve();
  await h.store.getState().saveConfigPatch({memory_cross_session:false});release();await staleRead;
  assert.equal(h.store.getState().config.memory_cross_session,false);assert.equal(h.store.getState().loading,false);return {oldReadDiscarded:true};
 });
 console.log(JSON.stringify({scope:'post-repair round 2; real production stores and isolated Tauri mocks',results},null,2));
})().catch(error=>{console.error(error);process.exitCode=1});
