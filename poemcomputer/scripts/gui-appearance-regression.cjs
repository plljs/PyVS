const fs = require('node:fs');
const path = require('node:path');
const vm = require('node:vm');
const assert = require('node:assert/strict');
const ui = path.resolve(__dirname, '../crates/poem-gui/ui');
const ts = require(path.join(ui, 'node_modules/typescript'));
const styles = new Map();
const root = { dataset: { theme: 'dark' }, style: { setProperty: (key, value) => styles.set(key, value), removeProperty: key => styles.delete(key) } };
let systemReduced = false;
function load(file, dependencies = {}) {
  const module = { exports: {} };
  const code = ts.transpileModule(fs.readFileSync(path.join(ui, 'src', file), 'utf8'), { compilerOptions: { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2022 } }).outputText;
  vm.runInNewContext(code, { module, exports: module.exports, document: { documentElement: root }, window: { matchMedia: () => ({ matches: systemReduced }) }, require: name => dependencies[name] });
  return module.exports;
}
const appearance = load('utils/appearance.ts');
const normalized = appearance.normalizeAppearance({ chatSize: 999, blur: -1, diffSize: NaN, uiFont: 'invalid', dark: { accent: 'url(bad)', background: '#123456' } });
assert.equal(normalized.chatSize, 32);
assert.equal(normalized.blur, 0);
assert.equal(normalized.diffSize, 12);
assert.equal(normalized.uiFont, 'system');
assert.equal(normalized.dark.accent, '');
assert.equal(appearance.appearanceDefaults.dark.background, '');
appearance.applyAppearance({ chatSize: 19, diffSize: 16, blur: 0, motion: 'reduced', dark: { accent: '#123456', background: '#222222' } });
assert.equal(styles.get('--appearance-chatSize'), '19px');
assert.equal(styles.get('--appearance-diffSize'), '16px');
assert.equal(styles.get('--glass-blur'), 'blur(0px) saturate(112%)');
assert.equal(styles.get('--duration-panel'), '0ms');
assert.equal(styles.get('--color-accent'), '#123456');
assert.equal(root.dataset.motion, 'reduced');
root.dataset.theme = 'light';
appearance.applyAppearance({ light: { foreground: '#111111' }, dark: { accent: '#123456' } });
assert.equal(styles.has('--color-accent'), false);
assert.equal(styles.has('--bg-app-gradient'), false);
assert.equal(styles.get('--color-text-primary'), '#111111');
systemReduced = true;
appearance.applyAppearance({ motion: 'system' });
assert.equal(root.dataset.motion, 'reduced');
appearance.applyAppearance({ motion: 'full', panelDuration: 500 });
assert.equal(root.dataset.motion, 'full');
assert.equal(styles.get('--duration-panel'), '500ms');
const calls = [];
const store = { config: { sandbox: { permissionPreset: 'ask_external', network: { allowedDomains: ['example.com'] } }, permission_rules: [{ id: 'allow', behavior: 'allow' }, { id: 'deny', behavior: 'deny' }, { id: 'hard', behavior: 'ask', hard_deny: true }] }, saveConfigPatch: async patch => calls.push(patch) };
const presets = load('services/permissionPresets.ts', { '../stores/useConfigStore': { useConfigStore: { getState: () => store } } });
(async () => {
  for (const item of presets.permissionPresets) {
    await presets.applyPermissionPreset(item.id);
    const patch = calls.at(-1);
    assert.equal(patch.sandbox.permissionPreset, item.id);
    assert.equal(patch.attachment_access_restricted, item.id !== 'full_access');
    assert.equal(patch.sandbox.network.allowedDomains[0], 'example.com');
    assert.deepEqual(Array.from(patch.permission_rules, rule => rule.id), ['deny', 'hard']);
  }
  await assert.rejects(() => presets.applyPermissionPreset('bogus'));
  store.config = null;
  await assert.rejects(() => presets.applyPermissionPreset('full_access'));
  console.log('PASS: appearance bounds, malformed settings, independent theme colors, reset, blur, reduced motion, live tokens; permission presets persist actual patches and retain hard denials.');
})().catch(error => { console.error(error); process.exitCode = 1; });
