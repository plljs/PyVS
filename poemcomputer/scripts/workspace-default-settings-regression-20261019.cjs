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
  const messages = JSON.parse(fs.readFileSync(path.join(root, 'crates/poem-gui/ui/src/locales/zh-CN.json'), 'utf8'));
  const mocks = {
    '../i18n': { translateCurrent(key, params = {}) { return Object.entries(params).reduce((text, [name, value]) => text.replaceAll(`{${name}}`, String(value)), messages[key] || key); } },
    zustand: uiRequire('zustand'), '@tauri-apps/api/core': { invoke },
    '../utils/appearance': { applyAppearance() {} }, '../utils/theme': { applyTheme() {} },
    '../utils/toast': { showError() {}, showWarning() {}, showSuccess() {} }, '../utils/errors': { formatInvokeError: String },
  };
  vm.runInNewContext(code, { exports: exported, require: name => {
    if (!(name in mocks)) throw new Error(`unexpected import ${name}`);
    return mocks[name];
  }, console: { info() {}, error() {} }, Promise, Set });
  return { store: exported.useConfigStore, state, calls, disk: () => disk, setDisk: value => { disk = clone(value); } };
}



(async()=>{
 const f=setup();await f.store.getState().loadConfig();
 f.store.getState().updateConfig({default_work_directory:'D:/new-work',theme:'light'});
 await f.store.getState().saveConfigToWorkspace(f.store.getState().config);
 const writes=f.calls.filter(call=>call.command==='patch_settings');
 assert.equal(writes.length,2);assert.equal(writes[0].args.scope,'user');assert.equal(writes[0].args.updates.default_work_directory,'D:/new-work');
 assert.equal(writes[1].args.scope,'workspace');assert.equal(writes[1].args.updates.theme,'light');assert(!('default_work_directory' in writes[1].args.updates));
 assert.equal(f.disk().default_work_directory,'D:/new-work');assert.equal(f.store.getState().dirty,false);
 await f.store.getState().loadConfig('D:/another-session');
 assert.equal(f.calls.filter(call=>call.command==='get_settings_config').at(-1).args.workingDirectory,'D:/another-session');
 console.log('PASS default-work draft is saved globally before workspace edits; explicit session workspace is used for settings reads.');
})().catch(error=>{console.error(error);process.exitCode=1});
