const fs = require('node:fs');
const path = require('node:path');
const vm = require('node:vm');
const assert = require('node:assert/strict');
const ui = path.resolve(__dirname, '../crates/poem-gui/ui');
const ts = require(path.join(ui, 'node_modules/typescript'));
const events = [];
const cache = new Map();
const jsx = (type, props) => ({type, props: props || {}});
function load(file) {
  if (cache.has(file)) return cache.get(file).exports;
  const module = {exports: {}}; cache.set(file, module);
  const source = fs.readFileSync(file, 'utf8');
  const requireModule = name => {
    if (name === 'react') return {memo: component => component, useState: () => [true, () => {}], useEffect: () => {}};
    if (name === 'react/jsx-runtime') return {jsx, jsxs: jsx};
    if (name.includes('i18n')) return {translateCurrent: key => key, translate: (_locale,key) => key, useI18n: () => ({t:key=>key})};
    if (name.includes('CodeBlock')) return {inferCodeLanguage: () => undefined};
    if (name.includes('StructuredToolValue')) return {formatToolValuePlain: value => JSON.stringify(value) || ''};
    if (name.endsWith('/todos')) return {todoItemsFromToolUse: () => null};
    if (name.includes('lucide-react') || name.includes('ToolResultView') || name.includes('CodeBlock') || name.includes('useConfigStore')) return {};
    const target = path.resolve(path.dirname(file), name);
    return load(fs.existsSync(target+'.ts') ? target+'.ts' : target+'.tsx');
  };
  vm.runInNewContext(ts.transpileModule(source, {compilerOptions: {module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2022, jsx: ts.JsxEmit.ReactJSX}}).outputText, {
    module, exports: module.exports, require: requireModule,
    window: {dispatchEvent: event => events.push(event)},
    CustomEvent: class {constructor(type, init) {this.type=type;this.detail=init.detail;}},
  }, {filename:file});
  return module.exports;
}
const {CollapsibleToolResult} = load(path.join(ui, 'src/components/conversation/CollapsibleContent.tsx'));
function all(node) {
  if (!node || typeof node !== 'object') return [];
  return [node, ...[node.props?.children].flat(Infinity).flatMap(all)];
}
for (const status of ['complete','running','error']) {
  const row=CollapsibleToolResult({toolName:'Agent',result:{content:[{type:'text',text:JSON.stringify({agentId:'durable-worker',status:'async_launched'})}]},input:{name:'wrong-fallback',prompt:'inspect'},status,sessionId:'restored-parent',expandSignal:1});
  const nodes=all(row);
  const button=nodes.find(node=>node.type==='button');
  assert.equal(button.props.disabled,false);
  assert.equal(button.props['aria-expanded'],undefined);
  assert.equal(nodes.some(node=>node.props?.className==='tool-detail-label'),false,'Agent must never expand raw inputs or results');
  button.props.onClick();
  assert.equal(events.at(-1).type,'poemai:open-subagent');
  assert.equal(events.at(-1).detail.agent.id,'durable-worker');
  assert.equal(events.at(-1).detail.parentSessionId,'restored-parent');
}
const missing=all(CollapsibleToolResult({toolName:'Agent',result:undefined,status:'running',sessionId:'parent'})).find(node=>node.type==='button');
assert.equal(missing.props.disabled,true);
const normal=all(CollapsibleToolResult({toolName:'Other',result:'normal',status:'complete',sessionId:'parent'})).find(node=>node.type==='button');
assert.equal(normal.props['aria-expanded'],true,'Non-Agent tools retain expandable details');
console.log('PASS: actual Agent component dispatches right-panel navigation; complete/running/error rows never expand; missing identity is guarded; other tools retain expansion.');
