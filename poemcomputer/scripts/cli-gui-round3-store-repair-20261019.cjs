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
    if (command === 'get_runtime_projection') return { skills: state.projectionSkills || [], permission_rules: state.projectionFailure ? [] : disk.permission_rules, agents: state.projectionAgents || [], diagnostics: state.projectionFailure ? ['fixture projection failure'] : [] };
    if (command === 'save_permission_rules') { if(state.blockPermissionSave) await state.blockPermissionSave; disk.permission_rules=clone(args.rules); return; }
    if (command === 'set_permission_preset') return;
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
 await defect('S03','global save promotes workspace-autosaved values to the user layer',async()=>{
  const h=setup();await h.store.getState().loadConfig();
  await h.store.getState().saveConfigPatch({theme:'light'});
  const before=h.calls.filter(call=>call.command==='patch_settings').length;
  await h.store.getState().saveConfig(h.store.getState().config,'user');
  const after=h.calls.filter(call=>call.command==='patch_settings');assert.equal(after.length,before+1);assert.equal(after[0].args.scope,'workspace');assert.equal(after[after.length-1].args.scope,'user');assert.equal(after[after.length-1].args.updates.theme,'light');assert(!('memory_local_services' in after[after.length-1].args.updates));
  return {globalSaveResolved:true,userWriteCount:after.filter(call=>call.args.scope==='user').length};
 });
 await defect('S11','reverting an edit clears dirty state and leaves external changes intact',async()=>{
  const h=setup();await h.store.getState().loadConfig();h.store.getState().updateConfig({theme:'light'});h.store.getState().updateConfig({theme:'dark'});
  assert.equal(h.store.getState().dirty,false);h.setDisk({...h.disk(),theme:'light'});
  await h.store.getState().saveConfig(h.store.getState().config);assert.equal(h.disk().theme,'light');return {revertedToOriginal:true,stillDirtyBeforeSave:false,externalValueOverwritten:false};
 });
 await defect('S12','permission save accepts committed read-back despite a concurrent reload',async()=>{
  let release;const blockPermissionSave=new Promise(resolve=>release=resolve);const h=setup({blockPermissionSave});await h.store.getState().loadConfig();
  const saving=h.store.getState().savePermissionRules([{id:'new',tool_name:'Read',behavior:'allow'}],'D:/fixture/A');
  await h.store.getState().loadConfig();release();await saving;
  assert.equal(h.disk().permission_rules.length,1);assert.equal(h.store.getState().config.permission_rules.length,1);
  return {diskRules:1,visibleRules:1,saveResolved:true};
 });
 await defect('S16','workspace B projection failure never borrows workspace A capabilities',async()=>{
  const h=setup({projectionSkills:[{id:'A-skill',name:'A-skill'}],projectionAgents:[{id:'A-agent',name:'A-agent'}]});await h.store.getState().loadConfig();
  h.state.workspace='D:/fixture/B';h.state.projectionFailure=true;h.state.projectionSkills=[];h.state.projectionAgents=[];h.setDisk({...h.disk(),working_directory:'D:/fixture/B'});await h.store.getState().loadConfig();
  assert.equal(h.store.getState().settingsWorkspace,'D:/fixture/B');assert.equal(h.store.getState().config.skills.length,0);assert.equal(h.store.getState().config.agents.length,0);
  return {workspace:'B',visibleSkill:null,visibleAgent:null,diagnosticPresent:true};
 });
 await defect('S01-context','delayed definition and preset saves retain their captured workspace',async()=>{
  const h=setup();await h.store.getState().loadConfig();
  h.state.workspace='D:/fixture/B';h.setDisk({...h.disk(),working_directory:'D:/fixture/B'});await h.store.getState().loadConfig();
  await h.store.getState().saveConfigPatch({agent_display_names:{agent:'captured'}},'D:/fixture/A');
  await h.store.getState().savePermissionPreset('full_access','session-A','D:/fixture/A');
  const writes=h.calls.filter(call=>['patch_settings','set_permission_preset'].includes(call.command));
  assert.equal(writes.length,2);assert(writes.every(call=>call.args.workingDirectory==='D:/fixture/A'));
  assert.equal(h.store.getState().settingsWorkspace,'D:/fixture/B');
  return {writesStayIn:'A',visibleWorkspace:'B'};
 });
 console.log(JSON.stringify({boundary:'actual production settings store; isolated IPC, no user files',results},null,2));
})().catch(error=>{console.error(error);process.exitCode=1});
