const fs = require('node:fs');
const vm = require('node:vm');
const assert = require('node:assert/strict');

(async () => {
  const source = fs.readFileSync('crates/poem-gui/ui/src/components/layout/SubagentWorkspace.tsx', 'utf8');
  const marker = "await invoke('resume_agent_worker'";
  const position = source.indexOf(marker);
  assert(position > 0);
  const start = source.lastIndexOf('onClick={async () => {', position) + 'onClick={'.length;
  const end = source.indexOf("}}>{translateCurrent('subagentTree.resume')}", position);
  assert(end > start);
  const callback = source.slice(start, end + 1);
  let resolve, target, pending = false;
  const calls = [];
  const wait = new Promise(r => resolve = r);
  const action = vm.runInNewContext('(' + callback + ')', {
    selected: { id: 'selected-agent' }, parentSessionId: 'parent-a',
    setSending: value => pending = value, setSendError: () => {},
    invoke: (command, args) => { target = { command, ...args }; return wait; },
    refresh: async () => calls.push('refresh'), loadSnapshot: async id => calls.push(id),
    formatInvokeError: String,
  });
  const request = action();
  assert(pending);
  assert.equal(target.command, 'resume_agent_worker');
  assert.equal(target.workerId, 'selected-agent');
  assert.equal(target.parentSessionId, 'parent-a');
  resolve(); await request;
  assert(!pending);
  assert.deepEqual(calls, ['refresh', 'selected-agent']);
  console.log('PASS: actual resume action targets the selected child and refreshes its transcript.');

  const command = fs.readFileSync('crates/poem-gui/src/commands/session.rs', 'utf8');
  const begin = command.indexOf('pub fn import_session_bundle(');
  const body = command.slice(begin, command.indexOf('fn sync_imported_session_workspace', begin));
  assert(body.indexOf('prepare_session_bundle_import') < body.indexOf('cancel_query_for_session'));
  assert(body.indexOf('cancel_query_for_session') < body.indexOf('commit_session_bundle_import'));
  const app = fs.readFileSync('crates/poem-gui/src/app.rs', 'utf8');
  assert(app.includes('agent::resume_agent_worker,'));
  for (const locale of ['zh-CN', 'en-US']) {
    const dictionary = JSON.parse(fs.readFileSync(`crates/poem-gui/resources/language/${locale}.json`, 'utf8'));
    assert(dictionary['subagentTree.resume'], `${locale} needs a translated resume label`);
  }
  console.log('PASS: resume command is registered; import content preparation precedes cancellation.');
})().catch(error => { console.error(error); process.exitCode = 1; });
