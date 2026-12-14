// Exercise the actual hook's event ordering with deterministic animation timers.
// Run from ui/: node scripts/run-streaming-response-test.mjs
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import vm from 'node:vm';
import ts from 'typescript';

const source = readFileSync(new URL('../src/hooks/useStreamingResponse.ts', import.meta.url), 'utf8');
const compiled = ts.transpileModule(source, {
  compilerOptions: { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2022 },
}).outputText;

async function mount() {
  const listeners = new Map(), timers = new Map(), effects = [];
  let nextTimer = 0;
  const state = {
    messages: [{ id: 'answer', role: 'assistant', content: '', status: 'pending' }],
    isQuerying: false,
  };
  const update = (id, change) => {
    state.messages = state.messages.map(message => message.id === id ? change(message) : message);
  };
  Object.assign(state, {
    addMessage: message => state.messages.push(message),
    updateMessageContent: (id, content) => update(id, message => ({ ...message, content })),
    setMessageStatus: (id, status) => update(id, message => ({ ...message, status })),
    appendMessageThinking: (id, text) => update(id, message => ({ ...message, thinking: (message.thinking || '') + text })),
    moveMessageContentToThinking: id => update(id, message => ({ ...message, content: '', thinking: (message.thinking || '') + message.content })),
    attachToolUseToMessage: (id, tool) => update(id, message => ({ ...message, tool_uses: [...(message.tool_uses || []), tool] })),
    setMessageToolUses: (id, tools) => update(id, message => ({ ...message, tool_uses: tools })),
    startQuery: () => { state.isQuerying = true; },
    endQuery: () => { state.isQuerying = false; },
  });
  const store = () => state;
  store.getState = () => state;
  store.setState = change => Object.assign(state, change(state));
  const session = { currentSession: { id: 'session' } };
  const sessionStore = selector => selector(session);
  sessionStore.getState = () => session;
  const configStore = selector => selector({ config: { language: 'zh' } });
  configStore.getState = () => ({ config: { language: 'zh' } });
  const modules = {
    react: { useRef: value => ({ current: value }), useEffect: effect => effects.push(effect) },
    '@tauri-apps/api/core': { invoke: async () => { throw Error('Unexpected backend call'); } },
    '@tauri-apps/api/event': { listen: async (name, callback) => { listeners.set(name, callback); return () => listeners.delete(name); } },
    '../stores/useMessageStore': { useMessageStore: store },
    '../stores/useUIStore': { useUIStore: () => ({ addToast() {} }) },
    '../stores/usePermissionStore': { usePermissionStore: {} },
    '../stores/useUsageStore': { useUsageStore: {} },
    '../stores/useSessionStore': { useSessionStore: sessionStore },
    '../stores/useConfigStore': { useConfigStore: configStore },
    '../i18n': { translate: (_language, key) => key },
    '../utils/errors': { isQueryCancellation: () => false },
    '../utils/toolValues': { parseToolValue: value => value },
  };
  const context = vm.createContext({
    exports: {},
    require: name => { assert.ok(modules[name], `Unexpected import: ${name}`); return modules[name]; },
    console: { info() {}, debug() {}, warn() {} },
    window: {
      setTimeout: (callback, delay) => { const id = ++nextTimer; timers.set(id, { callback, delay }); return id; },
      clearTimeout: id => timers.delete(id),
    },
  });
  vm.runInContext(compiled, context);
  context.exports.useStreamingResponse();
  const cleanups = effects.map(effect => effect());
  await Promise.resolve();
  await Promise.resolve();
  assert.ok(listeners.has('query-event'));
  return {
    state,
    emit: (type, payload = {}) => listeners.get('query-event')({ payload: { type, sessionId: 'session', ...payload } }),
    flush() {
      for (let i = 0; i < 100; i++) {
        const pending = [...timers].find(([, timer]) => timer.delay < 1000);
        if (!pending) return;
        timers.delete(pending[0]);
        pending[1].callback();
      }
      throw Error('Animation queue did not drain');
    },
    close: () => cleanups.forEach(cleanup => cleanup?.()),
  };
}

const test = await mount();
try {
  test.emit('started');
  test.emit('content_delta', { delta: '工具前' });
  test.emit('message_complete', { role: 'assistant', content: '工具前', assistantSnapshot: { content: '工具前', thinking: '', process_items: [] } });
  test.flush();
  assert.equal(test.state.messages[0].content, '工具前', 'snapshot must consume pending animation text');
  test.emit('tool_call', { toolCall: { id: 'call', name: 'Read', input: {} } });
  test.emit('content_delta', { delta: '完成' });
  test.emit('message_complete', { role: 'assistant', content: '完成', assistantSnapshot: { content: '', thinking: '工具前完成', process_items: [{ type: 'text', text: '完成' }] } });
  assert.equal(test.state.messages[0].thinking, '工具前完成', 'full message must not append streamed process text twice');
  test.emit('message_complete', { role: 'user', content: '不应覆盖', assistantSnapshot: { content: '错误' } });
  assert.equal(test.state.messages[0].content, '', 'non-assistant message must not overwrite the answer');
  test.emit('assistant_message', { message: { content: '完成' } });
  test.emit('finished');
  test.flush();
  assert.equal(test.state.messages[0].content, '完成');
  assert.equal(test.state.messages[0].status, 'complete');
  assert.equal(test.state.isQuerying, false);
} finally { test.close(); }

const finalOnly = await mount();
try {
  finalOnly.emit('started');
  finalOnly.emit('tool_call', { toolCall: { id: 'call', name: 'Read', input: {} } });
  finalOnly.emit('content_delta', { delta: '完成' });
  finalOnly.emit('message_complete', { role: 'assistant', content: '完成', assistantSnapshot: { content: '', thinking: '完成', process_items: [{ type: 'text', text: '完成' }] } });
  finalOnly.emit('assistant_message', { message: { content: '完成' } });
  finalOnly.emit('finished');
  finalOnly.flush();
  assert.equal(finalOnly.state.messages[0].content, '完成', 'final answer identical to process text must survive');
  assert.equal(finalOnly.state.messages[0].thinking, '完成');
  assert.equal(finalOnly.state.messages[0].status, 'complete');
  finalOnly.state.messages[0].status = 'cancelled';
  finalOnly.emit('message_complete', { role: 'assistant', content: '迟到的消息', assistantSnapshot: { content: '迟到的消息', thinking: '', process_items: [] } });
  assert.equal(finalOnly.state.messages[0].status, 'cancelled', 'late snapshot must not revive a cancelled response');
  assert.equal(finalOnly.state.messages[0].content, '完成');
} finally { finalOnly.close(); }

console.log('Streaming response: 2 event sequences passed');
