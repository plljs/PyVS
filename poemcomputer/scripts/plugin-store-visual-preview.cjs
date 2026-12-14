const fs = require('node:fs');
const path = require('node:path');
const vm = require('node:vm');
const assert = require('node:assert/strict');
const ui = path.resolve(__dirname, '../crates/poem-gui/ui');
const ts = require(path.join(ui, 'node_modules/typescript'));
const dictionary = JSON.parse(fs.readFileSync(path.join(ui, 'src/locales/zh-CN.json'), 'utf8'));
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
  './PluginIcon': {PluginIcon:({name})=>require(path.join(ui,'node_modules/react')).createElement('span',{},name?.slice(0,1))},
  react,
  'react/jsx-runtime': require(path.join(ui, 'node_modules/react/jsx-runtime')),
  'react-dom': { createPortal: tree => tree },
  'lucide-react': require(path.join(ui, 'node_modules/lucide-react')),
  '@tauri-apps/api/core': { invoke },
  '../../stores/useConfigStore': { useConfigStore: () => ({ config: {} }) },
  '../../stores/useUIStore': { useUIStore: () => ({ addToast: () => {} }) },
  '../../utils/pluginCatalog': { loadPluginCatalog: async () => ({ items: [{ id: 'text-demo', name: 'text-demo', kind: 'plugin', origin: 'third_party', valid: true, runtimeId: 'text-demo', toggleSupported: true, manageSupported: true, runtime: 'declarative', categories: ['plugin', 'skill'], tags: [], children: [], diagnostics: [], enabled: true }], diagnostics: [] }) },
  '../../utils/errors': { formatInvokeError: String },
  '../../i18n': { useI18n: () => ({ t: (key, params) => { let value = dictionary[key] || key; for (const [name, replacement] of Object.entries(params || {})) value = value.replace('{'+name+'}', replacement); return value; } }) },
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

render();
const fixture = (id, name, kind, description) => ({id,name,kind,description,origin:'builtin',categories:[kind],enabled:true,toggleSupported:false,manageSupported:false,runtimeId:id,tags:[],children:[],capabilities:[]});
states[8] = [fixture('browser','Browser Use','mcp','浏览网页、收集信息，连接更广阔的世界。'),fixture('documents','Document Skills','skill','创建、阅读和编辑文档，让内容更进一步。'),fixture('code','代码工作空间','plugin','浏览项目与运行代码，将想法转化为成果。'),fixture('search','全局搜索','skill','快速发现文件、知识和工作空间中的内容。'),fixture('workflow','自动化工作流','workflow','连接多个任务，高效完成重复工作。'),fixture('core','PoemAI 核心能力','plugin','集成日常创作与对话所需的基础工具。')];
states[9] = false;
const React = require(path.join(ui, 'node_modules/react'));
const {renderToStaticMarkup} = require(path.join(ui, 'node_modules/react-dom/server'));
const cssFile = fs.readdirSync(path.join(ui,'dist/assets')).find(name => /^index-.*\.css$/.test(name));
const css = fs.readFileSync(path.join(ui,'dist/assets',cssFile),'utf8');
const vars = ':root{--color-bg-canvas:#fff;--color-bg-secondary:#f5f6f8;--color-bg-tertiary:#edf0f4;--color-border:#e6e8ed;--color-text-primary:#202938;--color-text-secondary:#798393;--color-accent:#1479eb;--color-success:#26936d;--hover-bg:#edf0f4}body{font-family:Inter,"Segoe UI","Microsoft YaHei",sans-serif;margin:0}';
const markup = renderToStaticMarkup(render());
fs.writeFileSync(path.resolve(__dirname,'../artifacts/plugin-store-preview.html'), '<!doctype html><html lang="zh-CN"><meta charset="UTF-8"><meta name="viewport" content="width=device-width,initial-scale=1"><style>'+css+vars+'</style>'+markup+'</html>');
console.log('Preview written to artifacts/plugin-store-preview.html');
