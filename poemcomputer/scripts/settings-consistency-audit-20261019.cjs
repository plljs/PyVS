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
  const state = { readFailure: false, failAfterSave: false, workspace: false, ...options };
  const exported = {};
  const invoke = async (command, args) => {
    calls.push({ command, args: clone(args) });
    if (command === 'get_base_config') {
      if (state.readFailure) throw new Error('fixture read-back failure');
      return clone(disk);
    }
    if (command === 'get_runtime_projection') return { skills: [], permission_rules: state.projectionFailure ? [] : disk.permission_rules, agents: [], diagnostics: state.projectionFailure ? ['fixture projection failure'] : [] };
    if (command === 'has_workspace_config') return state.workspace;
    if (command === 'save_config' || command === 'save_config_to_workspace') {
      if (state.blockSave) await state.blockSave;
      disk = clone(args.config);
      if (state.failAfterSave) state.readFailure = true;
      return;
    }
    throw new Error(`unexpected command ${command}`);
  };
  const mocks = {
    zustand: uiRequire('zustand'), '@tauri-apps/api/core': { invoke },
    '../utils/appearance': { applyAppearance() {} }, '../utils/theme': { applyTheme() {} },
    '../utils/toast': { showError() {} }, '../utils/errors': { formatInvokeError: String },
  };
  vm.runInNewContext(code, { exports: exported, require: name => {
    if (!(name in mocks)) throw new Error(`unexpected import ${name}`);
    return mocks[name];
  }, console: { info() {}, error() {} }, Promise, Set });
  return { store: exported.useConfigStore, state, calls, disk: () => disk, setDisk: value => { disk = clone(value); } };
}
const results = [];
async function observe(name, action) { await action(); results.push({ name, reproduced: true }); }
(async () => {
  await observe('unrelated autosave discards uncommitted runtime preference edits', async () => {
    const h = setup(); await h.store.getState().loadConfig();
    h.store.getState().updateConfig({ runtime_preferences: { environment: 'wsl' } });
    await h.store.getState().saveConfigPatch({ memory_cross_session: false });
    assert.equal(h.store.getState().config.runtime_preferences.environment, undefined);
  });
  await observe('queued nested patches overwrite a preceding sibling field change', async () => {
    const h = setup(); await h.store.getState().loadConfig();
    const scheduler = h.store.getState().config.memory_scheduler;
    const first = h.store.getState().saveConfigPatch({ memory_scheduler: { ...scheduler, enabled: true } });
    const second = h.store.getState().saveConfigPatch({ memory_scheduler: { ...scheduler, top_k: 9 } });
    await Promise.all([first, second]);
    assert.equal(h.disk().memory_scheduler.top_k, 9);
    assert.equal(h.disk().memory_scheduler.enabled, false);
  });
  await observe('queued whole-config save reverts an earlier memory-mode patch', async () => {
    const h = setup(); await h.store.getState().loadConfig();
    const old = clone(h.store.getState().config);
    await Promise.all([
      h.store.getState().saveConfigPatch({ memory_mode: 'native' }),
      h.store.getState().saveConfig({ ...old, language: 'en-US' }),
    ]);
    assert.equal(h.disk().memory_mode, 'memos');
    assert.equal(h.disk().language, 'en-US');
  });
  await observe('dedup signature survives reload and suppresses an explicitly requested restore', async () => {
    const h = setup(); await h.store.getState().loadConfig();
    const requested = clone(h.store.getState().config);
    await h.store.getState().saveConfig(requested);
    h.setDisk({ ...h.disk(), memory_mode: 'native' });
    await h.store.getState().loadConfig();
    const before = h.calls.filter(call => call.command === 'save_config').length;
    await h.store.getState().saveConfig(requested);
    assert.equal(h.calls.filter(call => call.command === 'save_config').length, before);
    assert.equal(h.disk().memory_mode, 'native');
  });
  await observe('save read-back failure marks signature successful and retry skips verification', async () => {
    const h = setup(); await h.store.getState().loadConfig();
    const requested = { ...h.store.getState().config, memory_mode: 'native' };
    h.state.failAfterSave = true;
    await assert.rejects(h.store.getState().saveConfig(requested));
    assert.equal(h.disk().memory_mode, 'native');
    assert.equal(h.store.getState().config.memory_mode, 'memos');
    h.state.failAfterSave = false; h.state.readFailure = false;
    await h.store.getState().saveConfig(requested);
    assert.equal(h.store.getState().config.memory_mode, 'memos');
  });
  await observe('duplicate pending save reports success before original request fails', async () => {
    let reject; const blockSave = new Promise((_, no) => { reject = no; });
    const h = setup({ blockSave }); await h.store.getState().loadConfig();
    const requested = clone(h.store.getState().config);
    const first = h.store.getState().saveConfig(requested);
    const failure = assert.rejects(first);
    await h.store.getState().saveConfig(requested);
    reject(new Error('fixture disk failure'));
    await failure;
  });
  await observe('failed runtime projection empties rules sent by an unrelated setting save', async () => {
    const h = setup({ projectionFailure: true });
    h.setDisk({ ...h.disk(), permission_rules: [{ id: 'deny-rule', tool_name: 'Bash', behavior: 'deny' }] });
    await h.store.getState().loadConfig();
    assert.equal(h.store.getState().config.permission_rules.length, 0);
    await h.store.getState().saveConfigPatch({ memory_cross_session: false });
    assert.equal(h.calls.find(call => call.command === 'save_config').args.config.permission_rules.length, 0);
  });
  await observe('workspace scope flag is stale after a full save changes the directory', async () => {
    const h = setup(); await h.store.getState().loadConfig();
    h.state.workspace = true; // Target workspace B has a workspace settings file.
    await h.store.getState().saveConfig({ ...h.store.getState().config, working_directory: 'D:/fixture/B' });
    assert.equal(h.store.getState().hasWorkspaceConfig, false);
    await h.store.getState().saveConfigPatch({ memory_mode: 'native' });
    const writes = h.calls.filter(call => call.command.startsWith('save_config'));
    assert.equal(writes.at(-1).command, 'save_config');
  });
  console.log(JSON.stringify({ productionModule: 'ui/src/stores/useConfigStore.ts', backend: 'isolated mocks; no user files changed', results }, null, 2));
})().catch(error => { console.error(error); process.exitCode = 1; });
