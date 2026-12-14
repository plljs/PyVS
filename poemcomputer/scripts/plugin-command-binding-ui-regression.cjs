const fs = require('node:fs'), path = require('node:path'), vm = require('node:vm'), assert = require('node:assert/strict');
const ui = path.resolve(__dirname, '../crates/poem-gui/ui'), ts = require(path.join(ui, 'node_modules/typescript'));
const source = ts.createSourceFile('InputComposer.tsx', fs.readFileSync(path.join(ui, 'src/components/input/InputComposer.tsx'), 'utf8'), ts.ScriptTarget.Latest, true, ts.ScriptKind.TSX);
let branch;
function visit(node) {
  if (ts.isIfStatement(node) && node.expression.getText(source) === 'resolvedCommand.command.plugin') branch = node.getText(source);
  ts.forEachChild(node, visit);
}
visit(source); assert(branch);
function fixture(binding, fail = false) {
  const calls = [], ctx = { exports: {}, resolvedCommand: { command: { plugin: true, binding }, args: 'slides' }, selectedProfile: { profileId: 'profile', model: 'model' }, content: '/office slides',
    sendMessage: async (...args) => { calls.push(args); if (fail) throw Error('native rejected stale binding'); },
    setContent: fn => { ctx.content = fn(ctx.content); }, setShowCommandMenu: value => { ctx.menu = value; } };
  vm.runInContext(ts.transpileModule('exports.run=async()=>{' + branch + '}', { compilerOptions: { target: ts.ScriptTarget.ES2022, module: ts.ModuleKind.CommonJS } }).outputText, vm.createContext(ctx));
  return { ctx, calls };
}
(async () => {
  const binding = { name: 'suite:office', revision: 'r1', workspace: 'A', sessionId: 'session', sessionGeneration: '0' };
  const ok = fixture(binding); await ok.ctx.exports.run();
  assert.equal(ok.calls.length, 1); assert.equal(ok.calls[0][0], '/suite:office slides'); assert.equal(ok.calls[0][4], binding);
  assert.equal(ok.ctx.content, ''); assert.equal(ok.ctx.menu, false);
  const missing = fixture(null); await assert.rejects(missing.ctx.exports.run()); assert.equal(missing.calls.length, 0);
  const stale = fixture(binding, true); await assert.rejects(stale.ctx.exports.run()); assert.equal(stale.ctx.content, '/office slides');
  console.log('PASS: actual plugin command submission branch sends canonical prompt and binding once, rejects missing bindings and preserves input on failure. No actual WebView verification.');
})().catch(error => { console.error(error); process.exitCode = 1; });
