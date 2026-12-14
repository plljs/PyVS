import React from 'react';
import { createRoot } from 'react-dom/client';
import { usePanelStreaming } from './src/hooks/usePanelStreaming';
import { usePermissionStore } from './src/stores/usePermissionStore';
import { useUIStore } from './src/stores/useUIStore';
import { useConfigStore } from './src/stores/useConfigStore';
import { PermissionModal } from './src/components/common/PermissionModal';
import chinese from './src/locales/zh-CN.json';
import './src/index.css';

const callbacks = new Map<number, (event: unknown) => void>();
const listeners = new Map<string, number>();
let sequence = 0;
let pending: any[] = [];
let pendingReads = 0;
let dialogMounts = 0;
(window as any).__TAURI_INTERNALS__ = {
  transformCallback: (callback: (event: unknown) => void) => { callbacks.set(++sequence, callback); return sequence; },
  invoke: async (command: string, args: any) => {
    if (command === 'plugin:event|listen') { listeners.set(args.event, args.handler); return args.handler; }
    if (command === 'plugin:event|unlisten') { listeners.delete(args.event); return; }
    if (command === 'gui_load_locale') return chinese;
    if (command === 'list_pending_permissions') { pendingReads++; return structuredClone(pending); }
    if (command === 'submit_permission') { pending = pending.filter(item => item.requestId !== args.requestId); return [args.requestId]; }
    return null;
  },
};
new MutationObserver(records => {
  for (const record of records) for (const node of record.addedNodes) {
    if (node instanceof Element && (node.matches('[role="dialog"]') || node.querySelector('[role="dialog"]'))) dialogMounts++;
  }
}).observe(document.body, { childList: true, subtree: true });
useConfigStore.setState({ config: { language: 'zh-CN' } as any });
(window as any).permissionEventsTest = {
  ready: () => listeners.size === 2,
  pending: (requests: any[]) => { pending = requests; },
  emit: (event: string, payload: unknown) => callbacks.get(listeners.get(event)!)?.({ event, payload }),
  stats: () => ({ pendingReads, dialogMounts, queued: usePermissionStore.getState().requests.length }),
};
function Harness() {
  usePanelStreaming();
  const request = usePermissionStore(state => state.activeRequest);
  const shown = useUIStore(state => state.showPermissionDialog);
  const submit = (decision: 'allow' | 'deny') => {
    if (request) void usePermissionStore.getState().submitPermissionResponse(request.requestId, { decision });
  };
  return shown && request && <PermissionModal request={request}
    onAllow={() => submit('allow')} onDeny={() => submit('deny')}
    onAlwaysAllow={() => {}} onAllowSession={() => {}} onAllowPoemSession={() => {}}
    onAllowGlobalPoemSession={() => {}} onApplySuggestions={() => {}} onLater={() => {}} />;
}
createRoot(document.getElementById('test-root')!).render(<Harness />);
