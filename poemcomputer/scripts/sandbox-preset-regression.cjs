const assert = require('node:assert/strict');
const fs = require('node:fs');
const vm = require('node:vm');
const ts = require('../crates/poem-gui/ui/node_modules/typescript');
const source = fs.readFileSync('crates/poem-gui/ui/src/services/permissionPresets.ts', 'utf8').replace(/^import .*useConfigStore.*;\r?\n/m, '');
let saved;
const store = { config: null, saveConfigPatch: async patch => { saved = patch; } };
const moduleMock = { exports: {} };
vm.runInNewContext(ts.transpileModule(source, { compilerOptions: { module: ts.ModuleKind.CommonJS } }).outputText, {
 exports: moduleMock.exports, useConfigStore: {getState: () => store},
});
(async () => {
 for (const enabled of [true,false]) {
  for (const preset of ['ask_external','risk_only','full_access']) {
   store.config = {sandbox:{enabled,failIfUnavailable:enabled,allowUnsandboxedCommands:!enabled}, permission_rules:[{behavior:'deny'},{behavior:'allow'}]};
   await moduleMock.exports.applyPermissionPreset(preset);
   assert.equal(saved.sandbox.enabled,enabled);
   assert.equal(saved.sandbox.failIfUnavailable,enabled);
   assert.equal(saved.sandbox.allowUnsandboxedCommands,!enabled);
   assert.equal(saved.sandbox.permissionPreset,preset);
   assert.equal(saved.permission_rules.length,1);
  }
 }
 console.log('PASS all approval presets preserve isolation and explicit deny rules');
})().catch(error => { console.error(error); process.exitCode=1; });
