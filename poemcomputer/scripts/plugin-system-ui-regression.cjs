const fs = require('node:fs');
const path = require('node:path');
const vm = require('node:vm');
const assert = require('node:assert/strict');
const ui = path.resolve(__dirname, '../crates/poem-gui/ui');
const ts = require(path.join(ui, 'node_modules/typescript'));
const states = [];
const calls = [];
let cursor = 0;
const element = (type, props) => ({ type, props });
const react = {
  useState: initial => {
    const index = cursor++;
    if (!(index in states)) states[index] = typeof initial === 'function' ? initial() : initial;
    return [states[index], value => { states[index] = typeof value === 'function' ? value(states[index]) : value; }];
  },
  useMemo: fn => fn(),
  useRef: initial => ({current: initial}),
  useEffect: () => {},
};
const invoke = async (command, args) => {
  calls.push({ command, args });
  if (command === 'select_plugin_source') return args.directory ? 'D:/plugins/directory' : 'D:/plugins/local.pvix';
  if (command === 'manage_plugin') return args.action === 'inspect' ? '{"runtime":"declarative"}' : 'plugin: installed';
  if (command === 'list_plugins') return [{ id: 'text-demo', name: 'text-demo', valid: true, runtime: 'declarative', skills_count: 1, diagnostics: [], enabled: true }];
  return [];
};
const deps = {
  '../../utils/pluginIcons': { preparePluginIcon: async () => 'data:image/png;base64,iVBORw0KGgo=' },
  react,
  'react/jsx-runtime': { jsx: element, jsxs: element },
  'react-dom': { createPortal: tree => tree },
  'lucide-react': new Proxy({}, { get: (_, name) => name }),
  '@tauri-apps/api/core': { invoke },
  '../../stores/useConfigStore': { useConfigStore: () => ({ config: {} }) },
  '../../stores/useUIStore': { useUIStore: () => ({ addToast: () => {} }) },
  '../../utils/pluginCatalog': { loadPluginCatalog: async () => ({ items: [{ id: 'text-demo', name: 'text-demo', kind: 'plugin', origin: 'third_party', valid: true, runtimeId: 'text-demo', toggleSupported: true, manageSupported: true, runtime: 'declarative', categories: ['plugin', 'skill'], tags: [], children: [], diagnostics: [], enabled: true }], diagnostics: [] }) },
  '../../utils/errors': { formatInvokeError: String },
  '../../i18n': { translateCurrent:key=>JSON.parse(fs.readFileSync(path.join(ui,'src/locales/zh-CN.json'),'utf8'))[key]||key, useI18n: () => ({ t: key => key }) },
};
const moduleObject = { exports: {} };
const source = fs.readFileSync(path.join(ui, 'src/components/common/PluginMarketplaceModal.tsx'), 'utf8');
vm.runInNewContext(ts.transpileModule(source, { compilerOptions: { module: ts.ModuleKind.CommonJS, jsx: ts.JsxEmit.ReactJSX, target: ts.ScriptTarget.ES2022 } }).outputText, {
  module: moduleObject, exports: moduleObject.exports,
  require: name => deps[name] || {}, document: { body: {} }, window: { dispatchEvent: () => {} }, Event: class { constructor(type) { this.type = type; } }, console,
});
const render = () => { cursor = 0; return moduleObject.exports.PluginMarketplaceModal({ onClose: () => {} }); };
function find(node, predicate) {
  if (!node || typeof node !== 'object') return undefined;
  if (predicate(node)) return node;
  for (const child of [node.props?.children].flat(Infinity)) {
    const match = find(child, predicate);
    if (match) return match;
  }
}
const button = (tree, text) => find(tree, node => node.type === 'button' && (node.props.children === text || Array.isArray(node.props.children) && node.props.children.includes(text)));
const settle = () => new Promise(resolve => setImmediate(resolve));
(async () => {
  let tree = render();
  button(tree, 'plugins.store.local').props.onClick();
  tree = render();
  assert.equal(button(tree, '检查').props.disabled, true);
  find(tree, node => node.props?.id === 'local-plugin-source').props.onChange({ target: { value: 'D:/plugins/text-demo' } });
  tree = render();
  button(tree, '检查').props.onClick();
  await settle();
  assert.equal(calls[0].command, 'manage_plugin');
  assert.equal(calls[0].args.action, 'inspect');
  assert.equal(calls[0].args.source, 'D:/plugins/text-demo');
  tree = render();
  assert.equal(find(tree, node => node.type === 'details').props.open, true);
  button(tree, '安装').props.onClick();
  await settle();
  tree = render();
  const installedNav = find(tree, node => node.type === 'button' && Array.isArray(node.props.children) && node.props.children.some(child => child?.props?.children === 'plugins.store.nav.installed'));
  installedNav.props.onClick();
  tree = render();
  assert(find(tree, node => node.props?.item?.id === 'text-demo'), 'installed navigation shows installed plugins');
  find(tree, node => node.props?.['aria-label'] === '插件启用状态').props.onChange({ target: { value: 'disabled' } });
  tree = render();
  assert.equal(find(tree, node => node.props?.item?.id === 'text-demo'), undefined);
  find(tree, node => node.props?.['aria-label'] === '插件启用状态').props.onChange({ target: { value: 'enabled' } });
  tree = render();
  assert(find(tree, node => node.props?.item?.id === 'text-demo'));
  const selector = find(tree, node => node.props?.['aria-label'] === '选择要管理的已安装插件');
  selector.props.onChange({ target: { value: 'text-demo' } });
  tree = render();
  assert.equal(button(tree, '从所选文件或目录更新').props.disabled, false);
  assert.equal(button(tree, '卸载（可恢复）').props.disabled, false);
  button(tree, '从所选文件或目录更新').props.onClick();
  await settle();
  assert(calls.some(call => call.command === 'manage_plugin' && call.args.action === 'update' && call.args.pluginId === 'text-demo'));
  tree = render();
  button(tree, '卸载（可恢复）').props.onClick();
  await settle();
  assert(calls.some(call => call.command === 'manage_plugin' && call.args.action === 'remove' && call.args.pluginId === 'text-demo'));
  tree = render();
  button(tree, 'plugins.local.chooseFile').props.onClick();
  await settle();
  tree = render();
  assert.equal(find(tree, node => node.props?.id === 'local-plugin-source').props.value, 'D:/plugins/local.pvix');
  assert(calls.some(call => call.command === 'select_plugin_source' && call.args.directory === false));
  button(tree, 'plugins.local.chooseDirectory').props.onClick();
  await settle();
  tree = render();
  assert.equal(find(tree, node => node.props?.id === 'local-plugin-source').props.value, 'D:/plugins/directory');
  find(tree, node => node.props?.['aria-label'] === '选择要管理的已安装插件').props.onChange({ target: { value: 'text-demo' } });
  tree = render();
  button(tree, 'plugins.local.run').props.onClick();
  await settle();
  assert(calls.some(call => call.command === 'manage_plugin' && call.args.action === 'run' && call.args.pluginId === 'text-demo'));
  const installedItems = states.find(value => Array.isArray(value) && value.some(item => item.id === 'text-demo'));
  installedItems.find(item => item.id === 'text-demo').manageSupported = false;
  tree = render();
  assert.equal(button(tree, '从所选文件或目录更新').props.disabled, true, 'external source cannot be updated through local installer');
  assert.equal(button(tree, '卸载（可恢复）').props.disabled, true, 'external source cannot be removed through local installer');
  assert.equal(button(tree, 'plugins.local.run').props.disabled, false, 'external source remains callable');
  assert.equal(button(tree, 'plugins.local.importManaged').props.disabled, false);
  button(tree, 'plugins.local.importManaged').props.onClick();
  await settle();
  assert(calls.some(call => call.command === 'manage_plugin' && call.args.action === 'import' && call.args.pluginId === 'text-demo'));
  // Every category is functional, packages with Skill contributions are discoverable.
  const nav = label => find(tree, node => node.type === 'button' && Array.isArray(node.props.children) && node.props.children.some(child => child?.props?.children === label));
  nav('plugins.store.nav.skill').props.onClick();
  tree = render();
  assert(find(tree, node => node.props?.item?.id === 'text-demo'), 'Skill category includes package contributions');
  find(tree, node => node.type === 'input' && node.props['aria-label'] === 'plugins.store.search').props.onChange({target:{value:'missing term'}});
  tree = render();
  assert.equal(find(tree, node => node.props?.item?.id === 'text-demo'), undefined);
  find(tree, node => node.props?.['aria-label'] === 'plugins.store.clear').props.onClick();
  tree = render();
  find(tree, node => node.props?.item?.id === 'text-demo').props.onOpen();
  tree = render();
  assert(find(tree, node => node.props?.selected?.item?.id === 'text-demo'), 'card opens a detail view');
  find(tree, node => node.type === 'input' && node.props.type === 'file').props.onChange({target:{files:[{name:'custom.png'}],value:'custom.png'}});
  await settle();
  assert(calls.some(call => call.command === 'set_plugin_icon' && call.args.id === 'text-demo' && call.args.kind === 'plugin' && call.args.icon.startsWith('data:image/png;base64,')),'custom icon persists through the native API');
  tree = render();
  assert.equal(button(tree,'plugins.icon.restore').props.disabled,true,'default icons cannot be reset unnecessarily');
  states[7].item.iconCustomized=true;
  tree=render();
  button(tree,'plugins.icon.restore').props.onClick();
  await settle();
  assert(calls.some(call => call.command==='set_plugin_icon' && call.args.icon===null),'reset removes only the custom override');
  tree=render();

  find(tree, node => node.props?.['aria-label'] === 'plugins.marketplace.back').props.onClick();
  tree = render();
  nav('plugins.store.nav.mcp').props.onClick();
  tree = render();
  assert.equal(find(tree, node => node.props?.item?.id === 'text-demo'), undefined, 'MCP filter excludes unrelated packages');
  console.log('Plugin GUI file/directory selection, inspect/install/update/remove/run and result visibility: passed');
})().catch(error => { console.error(error); process.exitCode = 1; });
