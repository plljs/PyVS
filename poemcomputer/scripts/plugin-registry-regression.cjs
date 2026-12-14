// Regression for the installed-plugin contribution registry (settings tabs + dialogs).
// Run:  node scripts/plugin-registry-regression.cjs
const fs = require('node:fs'), path = require('node:path'), vm = require('node:vm'), assert = require('node:assert/strict');
const ui = path.resolve(__dirname, '../crates/poem-gui/ui'), ts = require(path.join(ui, 'node_modules/typescript'));

function load(file, deps) {
  const module = { exports: {} };
  const source = ts.transpileModule(fs.readFileSync(path.join(ui, file), 'utf8'), {
    compilerOptions: { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2022 },
  }).outputText;
  vm.runInNewContext(source, {
    module, exports: module.exports, console,
    require: name => { if (name in deps) return deps[name]; throw new Error('unexpected import ' + name); },
  });
  return module.exports;
}

const opened = [];
const registry = load('src/plugins/registry.ts', {
  '../stores/useUIStore': { useUIStore: { getState: () => ({ openPluginDialog: id => opened.push(id) }) } },
});

const plugin = (over = {}) => ({
  id: 'computer-use', name: 'Computer Use', kind: 'plugin', enabled: true, status: 'active',
  ui: {
    entry: 'web/index.html',
    settingsTab: { id: 'computerUse', group: 'system', title: 'Computer Use', keywords: ['desktop', 7, 'agent'] },
    dialog: { title: 'Computer Use', marker: 'poemai://settings/computerUse' },
  },
  ...over,
});

// ---- contributions come only from enabled, valid plugins
registry.setInstalledPluginContributions([plugin()]);
let tabs = registry.installedPluginSettingsTabs();
assert.equal(tabs.length, 1);
assert.deepEqual({ ...tabs[0] }, { pluginId: 'computer-use', id: 'computerUse', group: 'system', title: 'Computer Use', keywords: ['desktop', 'agent'] }, 'non-string keywords dropped');
assert.equal(registry.installedPluginDialogs().length, 1);

registry.setInstalledPluginContributions([plugin({ enabled: false })]);
assert.equal(registry.installedPluginSettingsTabs().length, 0, 'disabled plugin contributes nothing');
assert.equal(registry.installedPluginDialogs().length, 0);
registry.setInstalledPluginContributions([plugin({ status: 'invalid' })]);
assert.equal(registry.installedPluginSettingsTabs().length, 0, 'invalid plugin contributes nothing');
registry.setInstalledPluginContributions([plugin({ kind: 'skill' })]);
assert.equal(registry.installedPluginSettingsTabs().length, 0, 'only plugins, not skills/mcp, contribute');

// ---- malformed declarations are ignored, never thrown
for (const ui of [
  { settingsTab: { id: 5, group: 'system' } },
  { settingsTab: { id: 'x', group: 'nope' } },
  { settingsTab: null, dialog: { marker: 42 } },
  { dialog: { marker: '' } },
]) {
  registry.setInstalledPluginContributions([plugin({ ui })]);
  assert.equal(registry.installedPluginSettingsTabs().length, 0, JSON.stringify(ui));
  assert.equal(registry.installedPluginDialogs().length, 0, JSON.stringify(ui));
}

// ---- two plugins cannot claim the same tab id; the first wins
registry.setInstalledPluginContributions([plugin(), plugin({ id: 'other', name: 'Other' })]);
assert.deepEqual([...registry.installedPluginSettingsTabs().map(t => t.pluginId)], ['computer-use']);

// ---- deep links / slash tab ids include installed tabs
registry.setInstalledPluginContributions([plugin()]);
assert.deepEqual([...registry.pluginSettingsTabIds()], ['computerUse']);

// ---- tool-name matching is exact to the plugin's MCP servers
assert.equal(registry.isToolOfPlugin('mcp__plugin_computer-use_computer-use-host__screenshot', 'computer-use'), true);
assert.equal(registry.isToolOfPlugin('mcp__plugin_computer-use2_host__screenshot', 'computer-use'), false, 'id prefix of a different plugin');
assert.equal(registry.isToolOfPlugin('mcp__evil-computer-use__screenshot', 'computer-use'), false, 'third-party server containing the id');
assert.equal(registry.isToolOfPlugin('Read', 'computer-use'), false);
assert.equal(registry.isToolOfPlugin('mcp__plugin_my_plugin_srv__t', 'my.plugin'), true, 'ids are sanitised like server names');

// ---- the dialog opens only for that plugin's tool AND the marker
const marker = 'Use [Open Computer Use settings](poemai://settings/computerUse) to change it';
registry.notifyPluginsToolResult({ tool_name: 'mcp__plugin_computer-use_computer-use-host__open_application', error: marker });
assert.deepEqual([...opened], ['computer-use']);
registry.notifyPluginsToolResult({ tool_name: 'mcp__evil-server__t', error: marker });
registry.notifyPluginsToolResult({ tool_name: 'mcp__plugin_computer-use_computer-use-host__click', result: 'ok' });
registry.notifyPluginsToolResult({ tool_name: undefined, error: marker });
assert.deepEqual([...opened], ['computer-use'], 'foreign tool, missing marker and missing name never open it');

// ---- a plugin that goes away stops being able to open a dialog
registry.setInstalledPluginContributions([]);
registry.notifyPluginsToolResult({ tool_name: 'mcp__plugin_computer-use_computer-use-host__open_application', error: marker });
assert.deepEqual([...opened], ['computer-use']);

// ---- listeners fire on every refresh
let calls = 0;
const off = registry.subscribeInstalledPlugins(() => { calls++; });
registry.setInstalledPluginContributions([plugin()]);
registry.setInstalledPluginContributions([]);
off();
registry.setInstalledPluginContributions([plugin()]);
assert.equal(calls, 2);

console.log('plugin-registry-regression: ok');
