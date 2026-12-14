import React from 'react';
import { createRoot } from 'react-dom/client';
import { PermissionModal } from './src/components/common/PermissionModal';
import { usePermissionStore } from './src/stores/usePermissionStore';
import { useConfigStore } from './src/stores/useConfigStore';
import './src/index.css';
import chinese from './src/locales/zh-CN.json';

const calls: unknown[] = [];
let failed = false;
let setupSequence = 0;
(window as any).__TAURI_INTERNALS__ = {
  invoke: async (command: string, args: any) => {
    if (command === 'gui_load_locale') return chinese;
    if (command === 'submit_permission') {
      calls.push(args);
      await new Promise(resolve => setTimeout(resolve, 50));
      if (failed) throw new Error('permission persistence failed');
      return [args.requestId];
    }
    if (command === 'list_pending_permissions') return usePermissionStore.getState().requests;
    if (command === 'load_config') return { language: 'zh-CN' };
    return null;
  },
};
useConfigStore.setState({ config: { language: 'zh-CN' } as any });
function setup() {
  failed = false;
  calls.length = 0;
  usePermissionStore.setState({ requests: [], activeRequest: null });
  setupSequence++;
  for (let index = 0; index < 2; index++) usePermissionStore.getState().handlePermissionRequest({
    id: `test-${setupSequence}-${index}`, requestId: `test-${setupSequence}-${index}`, toolName: 'Bash',
    parameters: { command: 'echo hello', details: 'long\n'.repeat(120) }, reason: 'test permission',
    supportedDecisions: ['allow', 'allow_session', 'always_allow', 'deny'],
    suggestedAlwaysRule: 'echo hello',
  });
}
(window as any).permissionTest = { calls, setup, fail: () => { failed = true; }, state: () => usePermissionStore.getState(), replay: (request: any) => usePermissionStore.getState().handlePermissionRequest(request) };
setup();
function Harness() {
  const request = usePermissionStore(state => state.activeRequest);
  const requests = usePermissionStore(state => state.requests);
  const [busy, setBusy] = React.useState(false);
  const [error, setError] = React.useState('');
  const submit = async (decision: any, extra = {}) => {
    if (!request || busy) return;
    setBusy(true); setError('');
    try { await usePermissionStore.getState().submitPermissionResponse(request.requestId, { decision, ...extra }); }
    catch (error) { setError(String(error)); }
    finally { setBusy(false); }
  };
  return request && <PermissionModal request={request} queue={requests} queueLength={requests.length}
    submitting={busy} submissionError={error}
    onAllow={() => submit('allow')} onDeny={feedback => submit('deny', { feedback })}
    onAlwaysAllow={editedRule => submit('always_allow', { editedRule })}
    onAllowSession={() => submit('allow_session')} onAllowPoemSession={() => {}}
    onAllowGlobalPoemSession={() => {}} onApplySuggestions={() => {}} onLater={() => {}} />;
}
createRoot(document.getElementById('test-root')!).render(<Harness />);
