import React, { useState } from 'react';
import { createRoot } from 'react-dom/client';
import { usePanelStreaming } from './src/hooks/usePanelStreaming';
import { useMessageStore, type Message } from './src/stores/useMessageStore';
import { usePanelStore } from './src/stores/usePanelStore';
import { useSessionStore } from './src/stores/useSessionStore';
import { useConfigStore } from './src/stores/useConfigStore';
import { MessageItem } from './src/components/conversation/MessageItem';
import { initializeI18n } from './src/i18n';
import { applyAppearance } from './src/utils/appearance';
import chinese from './src/locales/zh-CN.json';
import './src/index.css';

const callbacks = new Map<number, (event: unknown) => void>();
const listeners = new Map<string, number>();
let sequence = 0;
(window as any).__TAURI_INTERNALS__ = {
  transformCallback: (callback: (event: unknown) => void) => { callbacks.set(++sequence, callback); return sequence; },
  invoke: async (command: string, args: any) => {
    if (command === 'plugin:event|listen') { listeners.set(args.event, args.handler); return args.handler; }
    if (command === 'plugin:event|unlisten') { listeners.delete(args.event); return; }
    if (command === 'gui_load_locale') return chinese;
    if (command === 'list_pending_permissions') return [];
    if (command === 'get_sessions') return [];
    return null;
  },
};
useConfigStore.setState({ config: { language: 'zh-CN' } as any });
const sessions = ['active-session', 'background-session'].map(id => ({ id, title: id, working_directory: 'D:/fixture' } as any));
useSessionStore.setState({ sessions, currentSession: sessions[0] });
const pending = (id: string): Message => ({ id, role: 'assistant', content: '', timestamp: Date.now(), status: 'pending' });
useMessageStore.setState({ messages: [pending('active-message')], isQuerying: true });
usePanelStore.setState({ activePanelId: 'active-panel', panels: [
  { id: 'active-panel', sessionId: sessions[0].id, title: '当前会话', messages: [], isQuerying: true, detached: false },
  { id: 'background-panel', sessionId: sessions[1].id, title: '后台会话', messages: [pending('background-message')], isQuerying: true, detached: false },
] });
await initializeI18n();
document.documentElement.classList.add('dark');
document.documentElement.dataset.theme = 'dark';
applyAppearance();

function emit(type: string, sessionId: string, extra: Record<string, unknown> = {}) {
  callbacks.get(listeners.get('query-event')!)?.({ payload: { type, sessionId, ...extra } });
}
const retry = (sessionId: string, attempt: number) => emit('api_retry', sessionId, {
  attempt, message: `模型请求暂时失败 · 自动重试 ${attempt}/10 · 等待 ${attempt === 2 ? 10 : 20} 秒 · fixture\n[api.provider_unavailable] HTTP 503：{"error":{"message":"Service temporarily unavailable"}}`,
});

function Harness() {
  usePanelStreaming();
  const messages = useMessageStore(state => state.messages);
  const isQuerying = useMessageStore(state => state.isQuerying);
  const background = usePanelStore(state => state.panels.find(panel => panel.id === 'background-panel'));
  const [showBackground, setShowBackground] = useState(false);
  const shown = showBackground ? background?.messages || [] : messages;
  const sessionId = showBackground ? 'background-session' : 'active-session';
  return <main style={{ background: 'var(--color-bg-main)', color: 'var(--color-text-primary)', minHeight: '100vh', padding: 20, maxWidth: 850, margin: 'auto' }}>
    <div className="flex flex-wrap gap-4 text-xs mb-4">
      <button onClick={() => retry('active-session', 2)}>当前会话重试</button>
      <button onClick={() => retry('active-session', 3)}>下一次重试</button>
      <button onClick={() => retry('background-session', 2)}>后台会话重试</button>
      <button onClick={() => setShowBackground(!showBackground)}>切换显示会话</button>
      <button onClick={() => { emit('content_delta', sessionId, { delta: '服务已恢复，回答继续。' }); emit('finished', sessionId); }}>恢复成功</button>
      <button onClick={() => emit('thinking_delta', sessionId, { thinking: '请求恢复后继续处理。' })}>思考继续</button>
      <button onClick={() => emit('error', sessionId, { message: '重试耗尽：HTTP 503 Service temporarily unavailable', code: 'api.provider_unavailable' })}>重试耗尽</button>
      <button onClick={() => emit('cancelled', sessionId)}>取消请求</button>
      <button onClick={() => { document.documentElement.classList.toggle('dark'); document.documentElement.dataset.theme = document.documentElement.classList.contains('dark') ? 'dark' : 'light'; }}>切换主题</button>
    </div>
    <output data-testid="state">{JSON.stringify({ activeQuerying: isQuerying, activeWarnings: messages.flatMap(m => m.process_items || []).filter(i => i.type === 'warning').length,
      backgroundQuerying: background?.isQuerying, backgroundWarnings: background?.messages.flatMap(m => m.process_items || []).filter(i => i.type === 'warning').length, visibleSession: sessionId })}</output>
    {shown.map(message => <MessageItem key={message.id} message={message} sessionId={sessionId} readOnly />)}
  </main>;
}
createRoot(document.getElementById('root')!).render(<Harness />);
