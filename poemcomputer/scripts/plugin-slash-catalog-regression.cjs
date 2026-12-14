// Exercise the actual command catalog module, without a WebView.
const fs = require('node:fs'), path = require('node:path'), vm = require('node:vm');
const assert = require('node:assert/strict');
const ui = path.resolve(__dirname, '../crates/poem-gui/ui');
const ts = require(path.join(ui, 'node_modules/typescript'));
let state = { config: { working_directory: 'A' } };
const listeners = new Set(), pending = [];
const store = { getState: () => state, subscribe: cb => { listeners.add(cb); return () => listeners.delete(cb); } };
function workspace(value) { state = { config: { working_directory: value } }; for (const cb of listeners) cb(state); }
const context = vm.createContext({ exports: {}, require: name => {
  if (name === '@tauri-apps/api/core') return { invoke: () => new Promise(resolve => pending.push(resolve)) };
  if (name.endsWith('useConfigStore')) return { useConfigStore: store };
  return {};
}});
vm.runInContext(ts.transpileModule(fs.readFileSync(path.join(ui, 'src/commands/slashCommands.ts'), 'utf8'), {
  compilerOptions: { target: ts.ScriptTarget.ES2022, module: ts.ModuleKind.CommonJS },
}).outputText, context);
const api = context.exports;
const catalog = new api.SlashCommandCatalog();
const resolve = input => api.resolveSlashCommand(input, catalog.commands('session'));
const entry = (name, plugin = false) => ({ name, description: name, aliases: [], plugin, binding: plugin ? { name: 'suite:' + name, revision: 'r1', workspace: 'A', sessionId: 'session', sessionGeneration: '0' } : null });
(async () => {
  let read = catalog.refresh('session'); pending.shift()([]); assert.equal(await read, true);
  read = catalog.refresh('session'); pending.shift()([entry('model'), entry('office', true)]); await read;
  assert.equal(resolve('/model').command.local, true, 'restored built-in presentation');
  assert.equal(resolve('/office').command.category, 'Plugins');
  assert.equal(resolve('/office').command.binding.revision, 'r1');
  assert.equal(resolve('/office').command.binding.name, 'suite:office');
  assert.equal(await api.executeLocalSlashCommand({ id: 'model', plugin: true }, ''), false);
  read = catalog.refresh('session'); workspace('B'); workspace('A'); pending.shift()([entry('stale', true)]);
  assert.equal(await read, false); assert.equal(resolve('/stale'), null);
  read = catalog.refresh('session', () => false); pending.shift()([entry('detached', true)]);
  assert.equal(await read, false);
  const older = catalog.refresh('session'), newer = catalog.refresh('session');
  const oldResolve = pending.shift(), newResolve = pending.shift();
  newResolve([entry('fresh', true)]); assert.equal(await newer, true);
  oldResolve([entry('old', true)]); assert.equal(await older, false);
  assert(resolve('/fresh')); assert.equal(resolve('/old'), null);
  const other = new api.SlashCommandCatalog();
  const firstPanel = catalog.refresh('session'), secondPanel = other.refresh('other-session');
  const firstResolve = pending.shift(), secondResolve = pending.shift();
  secondResolve([entry('other-office', true)]); assert.equal(await secondPanel, true);
  firstResolve([entry('my-office', true)]); assert.equal(await firstPanel, true);
  assert(resolve('/my-office'));
  assert.equal(resolve('/other-office'), null);
  assert(api.resolveSlashCommand('/other-office', other.commands('other-session')));
  assert.equal(api.resolveSlashCommand('/my-office', catalog.commands('replacement-session')), null);
  const unmount = catalog.mount();
  workspace('B'); workspace('A');
  assert.equal(resolve('/my-office'), null, 'settled cache invalidated across workspace ABA');
  assert(resolve('/goal pause'), 'native goal controls remain available while refreshing');
  const detachedRead = catalog.refresh('session');
  const detachedResolve = pending.shift();
  unmount(); detachedResolve([entry('detached-late', true)]);
  assert.equal(await detachedRead, false);
  assert.equal(resolve('/detached-late'), null);
  assert.equal(listeners.size, 0, 'all subscriptions released');
  console.log('PASS: actual per-panel slash catalogs isolate concurrent sessions, preserve built-in presentation, invalidate settled/pending ABA caches, reject detached/older reads and release subscriptions. No WebView verification.');
})().catch(error => { console.error(error); process.exitCode = 1; });
