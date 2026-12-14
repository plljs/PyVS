// Regression coverage for the actual production store, event handler and rule merger.
const fs = require('node:fs');
const vm = require('node:vm');
const assert = require('node:assert/strict');
const path = require('node:path');
const root = path.resolve(__dirname, '..');
const ts = require(path.join(root, 'crates/poem-gui/ui/node_modules/typescript'));
const read = file => fs.readFileSync(path.join(root, 'crates/poem-gui/ui/src', file), 'utf8');
function compile(source) {
  return ts.transpileModule(source, { compilerOptions: { target: ts.ScriptTarget.ES2020, module: ts.ModuleKind.CommonJS } }).outputText;
}
function load(source, dependencies = {}) {
  const context = { exports: {}, console, require: name => {
    assert(name in dependencies, `unexpected import ${name}`);
    return dependencies[name];
  }};
  vm.createContext(context);
  vm.runInContext(compile(source), context);
  return context.exports;
}
const create = initializer => {
  let state;
  const store = {getState: () => state};
  const set = update => { state = {...state, ...(typeof update === 'function' ? update(state) : update)}; };
  state = initializer(set, () => state);
  return store;
};
let backend = [];
let delayedRefresh;
let shown = false;
let dialogOpenCount = 0;
const configStore = { getState: () => ({ loadConfig: async () => {} }) };
const {usePermissionStore: store} = load(read('stores/usePermissionStore.ts'), {
  zustand: {create}, '@tauri-apps/api/core': { invoke: async command => {
    if (command === 'list_pending_permissions') return delayedRefresh ? delayedRefresh : backend;
    if (command === 'submit_permission') return ['interactive'];
    throw new Error(command);
  }}, './useConfigStore': {useConfigStore: configStore},
});
const source = read('hooks/usePanelStreaming.ts');
const context = {console, usePermissionStore: store, useUIStore: {getState: () => ({setShowPermissionDialog: value => {shown = value; if (value) dialogOpenCount++;}})}};
vm.createContext(context);
vm.runInContext(compile(source.slice(source.indexOf('function handlePermissionEvent('))), context);
const tick = () => new Promise(resolve => setImmediate(resolve));
const request = id => ({id, requestId: id, toolName: 'PowerShell', parameters: {}, reason: 'test'});
(async () => {
  context.handlePermissionEvent({toolUseId: 'auto-approved'}, 'zh');
  await tick();
  assert.equal(store.getState().requests.length, 0);
  assert.equal(shown, false, 'an empty pending queue must not create a dialog');
  backend = [request('interactive')];
  context.handlePermissionEvent({toolUseId: 'interactive', requiresInteraction:true}, 'zh');
  await tick();
  assert.equal(shown, true);
  assert.equal(store.getState().requests.length, 1);
  store.getState().resolvePermissionRequest('interactive');
  assert.equal(store.getState().activeRequest, null);
  shown = false;
  context.handlePermissionEvent({toolUseId: 'interactive', requiresInteraction:true}, 'zh');
  await tick();
  assert.equal(store.getState().requests.length, 0, 'resolved IDs defeat stale snapshots');
  let finish;
  delayedRefresh = new Promise(resolve => {finish = resolve;});
  const refresh = store.getState().refreshPendingPermissions();
  store.getState().resolvePermissionRequest('late-auto');
  finish([request('late-auto')]);
  await refresh;
  delayedRefresh = null;
  assert.equal(store.getState().requests.length, 0, 'in-flight refresh must not reopen auto-approval');
  // Feed a real response through the production global event dispatcher, even for a closed panel.
  const dispatcher = source.slice(source.indexOf('function handleQueryEvent('), source.indexOf('function handlePermissionEvent('));
  vm.runInContext(compile(dispatcher), context);
  // Assessment events must never even inspect pending requests or route to a panel.
  shown = false;
  dialogOpenCount = 0;
  backend = [request('unrelated-pending')];
  context.handleQueryEvent({type:'permission_evaluation', toolUseId:'auto-check', requiresInteraction:false}, () => {throw new Error('evaluation reached panel routing');}, 'zh');
  context.handlePermissionEvent({toolUseId:'auto-check', requiresInteraction:false}, 'zh');
  context.handleQueryEvent({type:'permission_response', toolUseId:'auto-check', behavior:'allow'}, () => {throw new Error('unexpected panel routing');}, 'zh');
  await tick();
  assert.equal(shown, false, 'automatic approval must not open any dialog, even an unrelated one');
  assert.equal(dialogOpenCount, 0, 'automatic approval must never briefly open a dialog');
  assert.equal(store.getState().requests.length, 0);
  const rust = fs.readFileSync(path.join(root, 'crates/poem-gui/src/commands/core.rs'), 'utf8');
  const evaluation = rust.slice(rust.indexOf('poem_protocol::QueryEvent::PermissionRequested { request } => {'), rust.indexOf('poem_protocol::QueryEvent::PermissionResolved { response } => {'));
  assert(evaluation.includes('"type": "permission_evaluation"'));
  assert(!evaluation.includes('"type": "permission_request"'), 'a pre-decision evaluation must never be broadcast as an interactive request');
  store.getState().handlePermissionRequest(request('closed-panel'));
  context.handleQueryEvent({type:'permission_response', toolUseId:'closed-panel', sessionId:'closed'}, () => {throw new Error('unexpected panel routing');}, 'zh');
  assert.equal(store.getState().activeRequest, null);
  const {mergePermissionToolRules: merge} = load(read('services/permissionRules.ts'));
  const original = [
    {id:'offline', tool_name:'mcp__cad__modify', behavior:'deny', hard_deny:true},
    {id:'wildcard', tool_name:'mcp__cad__*', behavior:'deny', hard_deny:true},
    {id:'case', tool_name:'read', behavior:'ask', hard_deny:false},
  ];
  const merged = merge(original, [{name:'Read', behavior:'deny', default_behavior:'ask'}], new Set(['Read']));
  assert.equal(merged.length, 3);
  assert.equal(merged.find(rule => rule.id === 'offline').hard_deny, true);
  assert.equal(merged.find(rule => rule.id === 'wildcard').behavior, 'deny');
  assert.equal(merged.filter(rule => rule.tool_name.toLowerCase() === 'read').length, 1);
  const reset = merge(merged, [{name:'Read', behavior:'ask', default_behavior:'ask'}], new Set(['Read']), new Set(['Read']));
  assert.equal(reset.length, 2, 'reset removes only the selected exact override');
  const explicitAllow = merge(original, [{name:'Read', behavior:'allow', default_behavior:'allow'}], new Set(['Read']));
  assert.equal(explicitAllow.find(rule => rule.tool_name === 'Read').behavior, 'allow', 'explicit selection must survive a preset-to-custom transition');
  let selected;
  const presets = load(read('services/permissionPresets.ts'), {'../stores/useConfigStore': {useConfigStore: {getState: () => ({savePermissionPreset: async (preset, sessionId) => {selected={preset, sessionId};}})}}});
  await presets.applyPermissionPreset('full_access', 'target-session');
  assert.equal(selected.preset, 'full_access');
  assert.equal(selected.sessionId, 'target-session');
  console.log('PASS authoritative pending queue, interactive display, resolved events, closed panels, late snapshots, hidden deny/wildcard preservation, case normalization, reset, non-destructive presets');
})().catch(error => {console.error(error);process.exitCode=1;});
