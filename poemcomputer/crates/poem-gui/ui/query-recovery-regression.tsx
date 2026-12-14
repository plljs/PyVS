import React, { useState } from 'react';
import { createRoot } from 'react-dom/client';
import { usePanelStreaming } from './src/hooks/usePanelStreaming';
import { useStreamingResponse } from './src/hooks/useStreamingResponse';
import { useMessageStore } from './src/stores/useMessageStore';
import { usePanelStore } from './src/stores/usePanelStore';
import { useSessionStore } from './src/stores/useSessionStore';
import { useConfigStore } from './src/stores/useConfigStore';
import { ResourceWorkspace } from './src/components/layout/ResourceWorkspace';
import { subagentMessages } from './src/utils/subagentMessages';
import { isQueryCancellation } from './src/utils/errors';
import { initializeI18n } from './src/i18n';
import chinese from './src/locales/zh-CN.json';
import './src/index.css';

const callbacks = new Map<number, Function>(), listeners = new Map<string, number>();
const writes: any[] = [], opened: string[] = [], previews: any[] = [];
let failBrowser = false;
let sequence = 0, release: (() => void) | undefined, hold = false, fail = false, rejectQuery = 'cancelled';
let user: any = { provider: 'openai', language: 'zh-CN', theme: 'dark' };
const workspaces: Record<string, any> = {};
(window as any).__TAURI_INTERNALS__ = {
  transformCallback: (callback: Function) => { callbacks.set(++sequence, callback); return sequence; },
  invoke: async (command: string, args: any) => {
    if (command === 'plugin:event|listen') { listeners.set(args.event, args.handler); return args.handler; }
    if (command === 'plugin:event|unlisten') { listeners.delete(args.event); return; }
    if (command === 'gui_load_locale') return chinese;
    if (command === 'get_settings_config') { const workspace = args.workingDirectory || 'D:/alpha'; return { config: { ...user, ...workspaces[workspace], working_directory: workspace }, workspace, sources: [] }; }
    if (command === 'get_runtime_projection') return { agents: [], skills: [], permission_rules: [] };
    if (command === 'patch_settings') {
      writes.push(structuredClone(args));
      if (hold) { hold = false; await new Promise<void>(resolve => { release = resolve; }); }
      if (fail) { fail = false; throw { code: 'gui.config.save_failed', detail: 'fixture disk failure' }; }
      if (args.scope === 'workspace' && 'provider' in args.updates) throw Error('provider must be user scoped');
      if (args.scope === 'user') Object.assign(user, args.updates);
      else Object.assign(workspaces[args.workingDirectory] ||= {}, args.updates);
      return { path: 'fixture-settings', application: 'next_query' };
    }
    if (command === 'open_web_link') { if(failBrowser){failBrowser=false;throw Error('fixture browser failed');}opened.push(args.url); return; }
    if (command === 'open_web_preview') {
      previews.push(structuredClone(args));
      throw Error('Unexpected standalone webview request');
    }
    if (command === 'process_query') {
      emit('started'); emit('content_delta', 'active', { delta: 'invoke partial result' });
      emit('cancelled');
      throw { code: rejectQuery === 'cancelled' ? 'gui.query.cancelled' : 'gui.query.failed', detail: rejectQuery === 'cancelled' ? '请求已取消' : 'fixture persistence failure' };
    }
    if (['list_sessions', 'list_pending_permissions'].includes(command)) return [];
    return null;
  },
};
(window as any).__TAURI_EVENT_PLUGIN_INTERNALS__ = { unregisterListener: () => {} };
await useConfigStore.getState().loadConfig('D:/alpha');
await initializeI18n();
const session = { id: 'active', title: 'active', working_directory: 'D:/alpha' } as any;
useSessionStore.setState({ currentSession: session, sessions: [session] });
function prepare() {
  useMessageStore.setState({ messages: [{ id: 'answer', role: 'assistant', content: '', timestamp: 1, status: 'pending' }], isQuerying: true });
  usePanelStore.setState({ activePanelId: 'panel', panels: [
    { id: 'panel', sessionId: 'active', title: 'active', messages: [], isQuerying: true, detached: false },
    { id: 'background', sessionId: 'background', title: 'background', messages: [{ id: 'background-answer', role: 'assistant', content: '', timestamp: 1, status: 'pending' }], isQuerying: true, detached: false },
  ] });
}
prepare();
function emit(type: string, sessionId = 'active', extra: any = {}) { callbacks.get(listeners.get('query-event')!)?.({ payload: { type, sessionId, ...extra } }); }
let choose: (mode: string) => void;
function Panel() { usePanelStreaming(); return null; }
function Legacy() { useStreamingResponse(); return null; }
function Harness() {
  const [mode, setMode] = useState('panel'); choose = setMode;
  return <main style={{ display: 'flex', height: '90vh' }}>{mode === 'panel' ? <Panel /> : mode === 'legacy' ? <Legacy /> :
    <ResourceWorkspace key={mode} resource={{ id: mode, kind: 'web', title: 'Example Domain fixture', target: `http://localhost:5219/${mode.startsWith('web-')?mode.slice(4):'example'}`, sessionId: 'active' }} onDirtyChange={() => {}} />}</main>;
}
(window as any).recovery = {
  ready: () => listeners.has('query-event'), writes, opened, previews, emit, prepare,
  failBrowser: () => { failBrowser = true; },
  mode: (mode: string) => choose(mode),
  state: () => ({ messages: useMessageStore.getState().messages, querying: useMessageStore.getState().isQuerying, panels: usePanelStore.getState().panels }),
  configRace: async () => {
    writes.length = 0; hold = true;
    const store = useConfigStore.getState();
    store.updateConfig({ provider: 'anthropic', model: 'selected-model' });
    const saving = store.saveConfigPatch({ provider: 'anthropic', model: 'selected-model' }, undefined, { silent: true });
    while (!release) await new Promise(resolve => setTimeout(resolve, 5));
    await useConfigStore.getState().loadConfig('D:/beta');
    release(); release = undefined; await saving;
    return { writes, workspace: useConfigStore.getState().settingsWorkspace, model: useConfigStore.getState().config?.model, alpha: workspaces['D:/alpha'], beta: workspaces['D:/beta'] };
  },
  explicitSave: async () => { writes.length = 0; await useConfigStore.getState().saveConfigPatch({ provider: 'openai', model: 'explicit-model' }, 'D:/explicit'); return writes; },
  failedSave: async () => { writes.length = 0; fail = true; try { await useConfigStore.getState().saveConfigPatch({ provider: 'openai', model: 'should-not-write' }, 'D:/failed', { silent: true }); return false; } catch { return writes.length === 1 && !workspaces['D:/failed']; } },
  subagentMessages, isQueryCancellation,
  rejectedQuery: async (outcome: string) => { prepare(); useMessageStore.setState({ messages: [], isQuerying: false }); rejectQuery = outcome; await useMessageStore.getState().sendMessage('fixture query'); return useMessageStore.getState().messages; },
  csp: (policy: string) => { const meta = document.createElement('meta'); meta.httpEquiv = 'Content-Security-Policy'; meta.content = policy; document.head.append(meta); },
};
createRoot(document.getElementById('root')!).render(<Harness />);
