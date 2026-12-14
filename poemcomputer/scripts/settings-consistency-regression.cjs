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
      return { config: clone(disk), workspace: state.workspace, sources: ['fixture-user.json'] };
    }
    if (command === 'get_runtime_projection') return { skills: [], permission_rules: state.projectionFailure ? [] : disk.permission_rules, agents: [], diagnostics: state.projectionFailure ? ['fixture projection failure'] : [] };
    if (command === 'has_workspace_config') return state.workspace;
    if (command === 'patch_settings') {
      if (state.rejectWrites) throw new Error('fixture write failure');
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
const results = [];
async function observe(name, action) { await action(); results.push({ name, passed: true }); }
(async () => {
  await observe('unrelated autosave preserves uncommitted drafts', async () => {
    const h = setup(); await h.store.getState().loadConfig();
    h.store.getState().updateConfig({ runtime_preferences: { environment: 'wsl' } });
    await h.store.getState().saveConfigPatch({ memory_cross_session: false });
    assert.equal(h.store.getState().config.runtime_preferences.environment, 'wsl');
    assert.equal(h.disk().runtime_preferences.environment, undefined);
    await h.store.getState().saveConfig(h.store.getState().config);
    assert.equal(h.disk().runtime_preferences.environment, 'wsl');
  });
  await observe('queued nested changes preserve preceding sibling fields', async () => {
    const h = setup(); await h.store.getState().loadConfig();
    const scheduler = h.store.getState().config.memory_scheduler;
    const first = h.store.getState().saveConfigPatch({ memory_scheduler: { ...scheduler, enabled: true } });
    const second = h.store.getState().saveConfigPatch({ memory_scheduler: { ...scheduler, top_k: 9 } });
    await Promise.all([first, second]);
    assert.equal(h.disk().memory_scheduler.top_k, 9);
    assert.equal(h.disk().memory_scheduler.enabled, true);
  });
  await observe('queued draft commit does not revert an earlier mode patch', async () => {
    const h = setup(); await h.store.getState().loadConfig();
    const old = clone(h.store.getState().config);
    await Promise.all([
      h.store.getState().saveConfigPatch({ memory_mode: 'native' }),
      h.store.getState().saveConfig({ ...old, language: 'en-US' }),
    ]);
    assert.equal(h.disk().memory_mode, 'native');
    assert.equal(h.disk().language, 'en-US');
  });
  await observe('explicit restore after reload is always persisted', async () => {
    const h = setup(); await h.store.getState().loadConfig();
    const requested = clone(h.store.getState().config);
    await h.store.getState().saveConfigPatch({theme:'dark'});
    h.setDisk({ ...h.disk(), memory_mode: 'native' });
    await h.store.getState().loadConfig();
    const before = h.calls.filter(call => call.command === 'patch_settings').length;
    await h.store.getState().saveConfig(requested);
    assert.equal(h.calls.filter(call => call.command === 'patch_settings').length, before + 1);
    assert.equal(h.disk().memory_mode, 'memos');
  });
  await observe('committed save reports read-back warning and explicit refresh recovers', async () => {
    const h = setup(); await h.store.getState().loadConfig();
    const requested = { ...h.store.getState().config, memory_mode: 'native' };
    h.state.failAfterSave = true;
    await h.store.getState().saveConfig(requested);
    assert.equal(h.disk().memory_mode, 'native');
    assert.equal(h.store.getState().config.memory_mode, 'native');
    assert.equal(h.store.getState().dirty, false);
    assert.match(h.store.getState().saveNotice, /重新读取失败/);
    h.state.failAfterSave = false; h.state.readFailure = false;
    await h.store.getState().loadConfig();
    assert.equal(h.store.getState().config.memory_mode, 'native');
  });
  await observe('pending duplicate requests do not report early success', async () => {
    let reject; const blockSave = new Promise((_, no) => { reject = no; });
    const h = setup({ blockSave }); await h.store.getState().loadConfig();
    const requested = {...h.store.getState().config,memory_mode:'native'};
    const first = h.store.getState().saveConfig(requested);
    const failure = assert.rejects(first);
    const second = h.store.getState().saveConfig(requested);
    const secondFailure = assert.rejects(second);
    let settled=false; second.then(()=>{settled=true;},()=>{settled=true;});
    await Promise.resolve(); assert.equal(settled,false);
    reject(new Error('fixture disk failure'));
    await Promise.all([failure,secondFailure]);
  });
  await observe('failed runtime projection cannot erase raw permission rules', async () => {
    const h = setup({ projectionFailure: true });
    h.setDisk({ ...h.disk(), permission_rules: [{ id: 'deny-rule', tool_name: 'Bash', behavior: 'deny' }] });
    await h.store.getState().loadConfig();
    assert.equal(h.store.getState().config.permission_rules.length, 1);
    await h.store.getState().saveConfigPatch({ memory_cross_session: false });
    assert.equal(h.disk().permission_rules.length,1);
    assert.equal('permission_rules' in h.calls.find(call => call.command === 'patch_settings').args.updates,false);
  });
  await observe('autosave uses the captured explicit workspace, not a cached existence flag', async () => {
    const h=setup(); await h.store.getState().loadConfig();
    h.state.workspace='D:/fixture/B'; await h.store.getState().loadConfig();
    h.store.setState({hasWorkspaceConfig:false});
    await h.store.getState().saveConfigPatch({memory_mode:'native'});
    const write=h.calls.find(call=>call.command==='patch_settings');
    assert.equal(write.args.scope,'workspace'); assert.equal(write.args.workingDirectory,'D:/fixture/B');
  });
  await observe('new edits made during a pending save remain dirty', async()=>{
    const h=setup(); await h.store.getState().loadConfig();
    h.store.getState().updateConfig({theme:'light'});
    const save=h.store.getState().saveConfigPatch({theme:'light'});
    h.store.getState().updateConfig({theme:'dark'}); await save;
    assert.equal(h.disk().theme,'light'); assert.equal(h.store.getState().config.theme,'dark');
    assert.equal(h.store.getState().dirty,true);
    await h.store.getState().saveConfig(h.store.getState().config); assert.equal(h.disk().theme,'dark');
  });
  await observe('workspace drafts are isolated and restored on return',async()=>{
    const h=setup(); await h.store.getState().loadConfig(); h.store.getState().updateConfig({theme:'light'});
    h.state.workspace='D:/fixture/B'; await h.store.getState().loadConfig(); assert.equal(h.store.getState().config.theme,'dark');
    h.state.workspace='D:/fixture/A'; await h.store.getState().loadConfig(); assert.equal(h.store.getState().config.theme,'light');
    h.store.getState().discardChanges(); assert.equal(h.store.getState().config.theme,'dark');
  });
  await observe('personal-default save submits only edited leaves', async()=>{
    const h=setup(); await h.store.getState().loadConfig();
    h.store.getState().updateConfig({appearance:{chatSize:19}});
    await h.store.getState().saveConfig(h.store.getState().config,'user');
    const writes=h.calls.filter(call=>call.command==='patch_settings');
    assert.equal(writes.length,1); assert.equal(writes[0].args.scope,'user');
    assert.deepEqual(Object.keys(writes[0].args.updates),['appearance']);
    assert.equal(writes[0].args.updates.appearance.chatSize,19);
    assert.equal('api_key' in writes[0].args.updates,false); assert.equal('memory_mode' in writes[0].args.updates,false);
  });
  await observe('saving unchanged settings never rewrites unrelated domains', async()=>{
    const h=setup(); await h.store.getState().loadConfig();
    await h.store.getState().saveConfig(h.store.getState().config,'user');
    assert.equal(h.calls.filter(call=>call.command==='patch_settings').length,0);
  });
  await observe('application-only switches and workspace edits use separate valid writes', async()=>{
    const h=setup(); await h.store.getState().loadConfig();
    h.store.getState().updateConfig({memory_local_services:{java:true},default_work_directory:'D:/work',theme:'light'});
    await h.store.getState().saveConfig(h.store.getState().config);
    const writes=h.calls.filter(call=>call.command==='patch_settings');
    assert.equal(writes.length,3);
    for(const write of writes) assert.equal(Object.keys(write.args.updates).length,1);
    assert.equal(writes[0].args.scope,'user');assert.equal(writes[1].args.scope,'user');assert.equal(writes[2].args.scope,'workspace');
    assert.equal(h.disk().theme,'light');assert.equal(h.disk().memory_local_services.java,true);
  });
  await observe('save readback retains the captured workspace', async()=>{
    const h=setup(); await h.store.getState().loadConfig();
    await h.store.getState().saveConfigPatch({theme:'light'},'D:/fixture/B');
    const read=h.calls.filter(call=>call.command==='get_settings_config').at(-1);
    assert.equal(read.args.workingDirectory,'D:/fixture/B');
  });
  await observe('failed writes preserve unsaved edits for retry', async()=>{
    const h=setup(); await h.store.getState().loadConfig();h.store.getState().updateConfig({appearance:{chatSize:23}});
    h.state.rejectWrites=true;await assert.rejects(h.store.getState().saveConfig(h.store.getState().config));
    assert.equal(h.store.getState().dirty,true);assert.equal(h.store.getState().config.appearance.chatSize,23);
    h.state.rejectWrites=false;await h.store.getState().saveConfig(h.store.getState().config);
    assert.equal(h.disk().appearance.chatSize,23);assert.equal(h.store.getState().dirty,false);
  });
  console.log(JSON.stringify({ productionModule: 'ui/src/stores/useConfigStore.ts', backend: 'isolated mocks; no user files changed', results }, null, 2));
})().catch(error => { console.error(error); process.exitCode = 1; });
