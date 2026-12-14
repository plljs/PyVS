const fs = require('node:fs');
const path = require('node:path');
const vm = require('node:vm');
const assert = require('node:assert/strict');
const ui = path.resolve(__dirname, '../crates/poem-gui/ui');
const ts = require(path.join(ui, 'node_modules/typescript'));
const React = require(path.join(ui, 'node_modules/react'));
const { renderToStaticMarkup } = require(path.join(ui, 'node_modules/react-dom/server'));
function load(file, dependencies) {
  const module = { exports: {} };
  const code = ts.transpileModule(fs.readFileSync(path.join(ui, 'src', file), 'utf8'), {
    compilerOptions: { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2022, jsx: ts.JsxEmit.ReactJSX },
  }).outputText;
  vm.runInNewContext(code, { module, exports: module.exports, require: name => {
    if (name in dependencies) return dependencies[name];
    return require(path.join(ui, 'node_modules', name));
  } });
  return module.exports;
}
const values = load('utils/toolValues.ts', {});
const changes = load('utils/fileChanges.ts', { './toolValues': values });
const { FileChangesWorkspace } = load('components/layout/FileChangesWorkspace.tsx', { '../../utils/fileChanges': changes, '../../services/fileActions': { changedFileAction: async () => {} } });
const selection = { sessionId: 'session', messageId: 'round', selectedPath: 'b.txt', files: [
  { path: 'a.txt', before: '', after: 'created\n', created: true },
  { path: 'b.txt', before: 'same\nold\n', after: 'same\nnew', created: false },
] };
const html = renderToStaticMarkup(React.createElement(FileChangesWorkspace, { selection, onClose() {} }));
assert.match(html, /b.txt 文件差异/);
assert.match(html, /diff-remove/);
assert.match(html, /diff-add/);
assert.match(html, /文件末尾换行已移除/);
assert.match(html, /aria-current="true"/);
assert.match(html, /关闭变更面板/);
for (const label of ['显示完整文件', '最初 → 最终', '展开全部', '折叠全部', '用 VS Code 打开文件', '在文件资源管理器中显示', '复制文件路径']) assert.ok(html.includes(label), label);
assert.doesNotMatch(html, /a.txt 文件差异/);
console.log('PASS: selected file, old/new diff, line numbers, newline removal, navigation and close controls.');

// Exercise actual component handlers without a browser or native app launches.
const frames = new Map();
let frame, cursor;
const hooks = {
  useState(initial) {
    const owner = frame, index = cursor++;
    if (!(index in owner)) owner[index] = typeof initial === 'function' ? initial() : initial;
    return [owner[index], value => { owner[index] = typeof value === 'function' ? value(owner[index]) : value; }];
  },
  useMemo: callback => callback(),
};
const interactive = load('components/layout/FileChangesWorkspace.tsx', {
  react: hooks, '../../utils/fileChanges': changes,
  '../../services/fileActions': { changedFileAction: async () => {} },
}).FileChangesWorkspace;
const interactiveSelection = { ...selection, files: selection.files.map(file => ({ ...file, revisions: [{ before: file.before, after: file.after, toolName: 'Edit' }] })) };
let nodes;
function renderTree(element) {
  if (!element || typeof element !== 'object') return;
  if (Array.isArray(element)) { element.forEach(renderTree); return; }
  if (typeof element.type === 'function' && ['FileChangesWorkspace', 'FileReview'].includes(element.type.name)) {
    const key = element.type.name + (element.props.file?.path || '');
    if (!frames.has(key)) frames.set(key, []);
    frame = frames.get(key); cursor = 0;
    renderTree(element.type(element.props));
  } else if (typeof element.type === 'string') {
    nodes.push(element); renderTree(element.props.children);
  }
}
function render() { nodes = []; renderTree(React.createElement(interactive, { selection: interactiveSelection, onClose() {} })); }
function button(label) { return nodes.find(node => node.type === 'button' && (node.props.children === label || node.props['aria-label'] === label)); }
render();
button('显示完整文件').props.onClick(); render();
assert.ok(button('仅显示修改上下文'));
nodes.find(node => node.type === 'select').props.onChange({ target: { value: '0' } }); render();
assert.equal(nodes.find(node => node.type === 'select').props.value, 0);
button('折叠全部').props.onClick(); render();
assert.equal(nodes.filter(node => node.props.hidden === true).length, 1);
button('展开全部').props.onClick(); render();
assert.ok(nodes.find(node => node.type === 'select' && node.props.value === 0));
assert.ok(button('仅显示修改上下文'));
assert.equal(nodes.filter(node => node.type === 'select').length, 2);
console.log('PASS: full/context toggle, per-edit revision switch, collapse/expand and retained review state.');
