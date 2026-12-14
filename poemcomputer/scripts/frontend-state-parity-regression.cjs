const fs = require('node:fs');
const path = require('node:path');
const vm = require('node:vm');
const assert = require('node:assert/strict');
const root = path.resolve(__dirname, '..');
const ts = require(path.join(root, 'crates/poem-gui/ui/node_modules/typescript'));
const calls = [];
let currentMessages = [];
let failRead = false;
let selectionRevision = 0;
let blockedRead = null;
const create = (initialize) => {
  let state;
  const get = () => state;
  const set = (update) => { state = { ...state, ...(typeof update === 'function' ? update(state) : update) }; };
  state = initialize(set, get);
  return { getState: get, setState: set };
};
const timingModule={exports:{}};
vm.runInNewContext(ts.transpileModule(fs.readFileSync(path.join(root,'crates/poem-gui/ui/src/utils/processTiming.ts'),'utf8'),{compilerOptions:{module:ts.ModuleKind.CommonJS}}).outputText,{module:timingModule,exports:timingModule.exports,Date});
const dependencies = {
  '../utils/sessionSelection':{isSessionSelectionSuperseded:()=>false,isCurrentSessionSelection:()=>true,nextSessionSelectionRevision:()=>++selectionRevision},
  '../utils/processTiming':timingModule.exports,
  zustand: { create },
  '@tauri-apps/api/core': { invoke: async (command, args) => {
    calls.push({ command, args });
    if (command === 'get_session_messages_by_id') {
      if (failRead) throw new Error('canonical store unavailable');
      if (args.sessionId === 'slow-A' && blockedRead) await blockedRead;
      return [{ id: args.sessionId + '-canonical', content: 'from CLI' }];
    }
  } },
  './useSessionStore': { useSessionStore: { getState: () => ({ setCurrentSessionById() {}, async switchSessionBackend() {} }) } },
  './useMessageStore': { useMessageStore: {
    getState: () => ({ replaceMessagesRaw: (messages) => { currentMessages = messages; } }),
    setState() {},
  } },
};
const moduleObject = { exports: {} };
const source = fs.readFileSync(path.join(root, 'crates/poem-gui/ui/src/stores/usePanelStore.ts'), 'utf8');
const compiled = ts.transpileModule(source, { compilerOptions: { module: ts.ModuleKind.CommonJS } }).outputText;
vm.runInNewContext(compiled, { module: moduleObject, exports: moduleObject.exports,
  require: (name) => { if (!dependencies[name]) throw new Error('Unexpected dependency: ' + name); return dependencies[name]; },
  console, queueMicrotask, setTimeout, clearTimeout,
});
(async () => {
  const store = moduleObject.exports.usePanelStore;
  store.setState({ panels: [{ id: 'panel-1', sessionId: 'old', messages: [{ id: 'old-message' }], isQuerying: false }], activePanelId: 'panel-1' });
  await store.getState().setPanelSession('panel-1', 'new');
  assert.equal(currentMessages[0].id, 'new-canonical');
  await store.getState().setPanelSession('panel-1', 'new');
  assert.equal(calls.filter((call) => call.command === 'get_session_messages_by_id').length, 2);
  store.setState({ panels: [{ id: 'panel-1', sessionId: 'new', messages: [{ id: 'streaming' }], isQuerying: true }] });
  await store.getState().setPanelSession('panel-1', 'new');
  assert.equal(currentMessages[0].id, 'streaming');
  assert.equal(calls.filter((call) => call.command === 'get_session_messages_by_id').length, 2);
  store.setState({ panels: [{ id: 'panel-1', sessionId: 'new', messages: [{ id: 'last-valid' }], isQuerying: false }] });
  failRead = true;
  await assert.rejects(store.getState().setPanelSession('panel-1', 'new'), /canonical store unavailable/);
  assert.equal(store.getState().panels[0].messages[0].id, 'last-valid');
  const original=store.getState().panels[0].messages;
  store.getState().forEventSession('closed-session').addMessage({id:'late-event'});
  assert.equal(store.getState().panels[0].messages,original);
  store.setState({panels:[{id:'background',sessionId:'bg',messages:[{id:'target',content:'move'},{id:'unrelated',content:'keep'}]}],activePanelId:'another'});
  store.getState().movePanelMessageContentToThinking('background','target');
  assert.equal(store.getState().panels[0].messages[1].content,'keep');
  store.getState().attachToolUseToPanelMessage('background','target',{tool_use_id:'tool-1',tool_name:'Read',status:'running',input:{path:'a'}});
  store.getState().attachToolUseToPanelMessage('background','target',{tool_use_id:'tool-1',tool_name:'Read',status:'complete',result:'done'});
  assert.equal(store.getState().panels[0].messages[0].tool_uses.length,1);
  assert.equal(store.getState().panels[0].messages[0].tool_uses[0].input.path,'a');
  failRead = false;
  let release; blockedRead = new Promise(resolve => { release = resolve; });
  store.setState({panels:[{id:'race-panel',sessionId:'old',messages:[],isQuerying:false}],activePanelId:'race-panel'});
  const first=store.getState().setPanelSession('race-panel','slow-A');
  await Promise.resolve();await Promise.resolve();
  await store.getState().setPanelSession('race-panel','latest-B');
  release();await first;
  assert.equal(store.getState().panels[0].sessionId,'latest-B');
  assert.equal(currentMessages[0].id,'latest-B-canonical');
  console.log('PASS: cross-session cache isolation, canonical reload, live stream preservation, read failure preservation, latest panel binding wins');
})().catch((error) => { console.error(error); process.exitCode = 1; });
