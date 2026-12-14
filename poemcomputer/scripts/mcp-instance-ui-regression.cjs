const fs = require('node:fs'), path = require('node:path'), vm = require('node:vm'), assert = require('node:assert/strict');
const ui = path.resolve(__dirname, '../crates/poem-gui/ui');
const ts = require(path.join(ui, 'node_modules/typescript'));
const React = require(path.join(ui, 'node_modules/react'));
const renderer = require(path.join(ui, 'node_modules/react-dom/server'));
const source = fs.readFileSync(path.join(ui, 'src/components/plugins/McpConnectionsPanel.tsx'), 'utf8');
const snapshot = {
  servers: [{name:'isolated',prompt_count:0,generation:1,supervisor:{state:'isolated',consecutiveFailures:3,failureBudget:3,retryAfterMs:0,manualRetryRequired:true}}], connected_count: 1, owned_connection_count: 0, tool_cache_entries: 0, cached_tool_count: 0,
  instances: [
    { instance_id: 'one:same:1', owner_id: 'owner-one', server_name: 'same', state: 'connected', generation: 1 },
    { instance_id: 'two:same:2', owner_id: 'owner-two', server_name: 'same', state: 'failed', generation: 2, error: 'child asset missing' },
  ],
  plugin_failures: [{ plugin_id: 'broken', stage: 'asset', path: 'missing.mjs', error: 'entry unavailable' }],
};
for (const locale of ['zh-CN', 'en-US']) {
  const dictionary = JSON.parse(fs.readFileSync(path.join(ui, 'src/locales', locale + '.json'), 'utf8'));
  assert.deepEqual(dictionary,JSON.parse(fs.readFileSync(path.join(ui,'../resources/language',locale+'.json'),'utf8')));
  const servers=['configured','on_demand','disabled','isolated','connected'].map(status=>({id:status,name:status,status,type:'stdio',disabled:status==='disabled'}));
  const state = [servers, snapshot, false, false, null, null]; let index = 0;
  const deps = {
    './McpSupervisorMaintenance': { McpSupervisorMaintenance: () => null },
    react: { ...React, useState: () => [state[index++], () => {}], useEffect: () => {} },
    'react/jsx-runtime': require(path.join(ui, 'node_modules/react/jsx-runtime')),
    '../settings/SettingsFieldHelp': { SettingsFieldHelp: ({ children }) => children, SettingsHelpIcon: () => null },
    '../../stores/useConfigStore': { useConfigStore: selector => selector({config:{working_directory:'D:/fixture'}}) },
    '../../stores/useUIStore': { useUIStore: () => ({ addToast: () => {} }) },
    '../../i18n': { useI18n: () => ({ t: key => { assert(dictionary[key], `${locale}: ${key}`); return dictionary[key]; } }) },
    '../../utils/errors': { formatInvokeError: String },
    '@tauri-apps/api/core': { invoke: async () => [] },
    'lucide-react': new Proxy({}, { get: () => () => React.createElement('svg') }),
  };
  const moduleObject = { exports: {} };
  vm.runInNewContext(ts.transpileModule(source, { compilerOptions: { module: ts.ModuleKind.CommonJS, jsx: ts.JsxEmit.ReactJSX, target: ts.ScriptTarget.ES2022 } }).outputText,
    { module: moduleObject, exports: moduleObject.exports, require: name => deps[name] || {} });
  const html = renderer.renderToStaticMarkup(React.createElement(moduleObject.exports.McpConnectionsPanel));
  for (const text of ['owner-one', 'owner-two', 'child asset missing', 'missing.mjs', 'entry unavailable']) assert(html.includes(text), text);
  assert.equal((html.match(/same ·/g) || []).length, 2);
  assert(html.includes('Owned connections: 0'));
  assert(html.includes('color:var(--color-text-secondary)">• '+dictionary['mcp.status.configured']));
  assert(html.includes('color:var(--color-text-secondary)">• '+dictionary['common.disabled']));
  assert(html.includes(dictionary['mcp.state.connected']));assert(html.includes(dictionary['mcp.state.isolatedHelp']));
  if(locale==='en-US')assert(!html.includes('手动重试'));
}
console.log('PASS: both locales expose distinct same-named owners, child failure, asset stage and separate connection count');
