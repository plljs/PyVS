const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');

const root = path.resolve(__dirname, '..');
const read = (file) => fs.readFileSync(path.join(root, file), 'utf8');
const app = read('crates/poem-gui/src/app.rs');
const account = read('crates/poem-gui/src/commands/account.rs');
const handler = app.match(/\.invoke_handler\(tauri::generate_handler!\[([\s\S]*?)\]\)/)?.[1];
assert.ok(handler, 'The production Tauri command handler must exist');
const registered = [...handler.matchAll(/\baccount::(account_\w+)\s*,/g)].map((match) => match[1]);
const commands = [...account.matchAll(/#\[tauri::command[^\]]*\]\s*pub\s+(?:async\s+)?fn\s+(account_\w+)/g)]
  .map((match) => match[1]);
assert.ok(commands.length > 0, 'Account commands must be discovered');
for (const command of commands) {
  assert.equal(registered.filter((name) => name === command).length, 1,
    `${command} must be registered exactly once in the production Tauri handler`);
}
assert.ok(/use crate::commands::\{[^}]*\baccount\b/s.test(app), 'The account module must be in scope');

const components = [
  'crates/poem-gui/ui/src/components/common/MobilePairDialog.tsx',
  'crates/poem-gui/ui/src/components/common/AccountPanel.tsx',
];
for (const file of components) {
  for (const [, command] of read(file).matchAll(/['"](account_\w+)['"]/g)) {
    assert.ok(commands.includes(command), `${file} invokes an undefined command: ${command}`);
    assert.ok(registered.includes(command), `${file} invokes an unregistered command: ${command}`);
  }
}
console.log(`PASS: ${commands.length} account commands are registered, including login, captcha and account panel calls.`);
