import React, { useState } from 'react';
import { createRoot } from 'react-dom/client';
import { InputComposer } from './src/components/input/InputComposer';
import { useConfigStore } from './src/stores/useConfigStore';
import { useMessageStore } from './src/stores/useMessageStore';
import { useSessionStore } from './src/stores/useSessionStore';
import { useUIStore } from './src/stores/useUIStore';
import { initializeI18n } from './src/i18n';
import chinese from './src/locales/zh-CN.json';
import './src/index.css';

// Only fixture credentials are used; no requests leave this browser harness.
const profiles = [
  { id: 'alpha', name: 'Alpha fixture', provider: 'openai', base_url: 'https://alpha.invalid/v1', api_key: 'fixture-alpha', model: 'alpha-default', models: ['alpha-other', 'alpha-default'], kind: 'text', enabled: true, max_tokens: 1234, timeout_ms: 19000 },
  { id: 'beta', name: 'Beta fixture', provider: 'anthropic', base_url: 'https://beta.invalid', api_key: 'fixture-beta', model: 'beta-default', models: ['beta-default'], kind: 'both', enabled: true, max_tokens: 2345, timeout_ms: 29000 },
  { id: 'mirror', name: 'Mirror fixture', provider: 'openai', base_url: 'https://mirror.invalid/v1', api_key: 'fixture-mirror', model: 'alpha-default', models: ['alpha-default'], kind: 'text', enabled: true, max_tokens: 1234, timeout_ms: 19000 },
];
const calls: any[] = [], sent: any[] = [];
let user: any = { api_key: '', base_url: profiles[0].base_url, provider: 'openai', model: 'alpha-default', theme: 'dark', language: 'zh-CN' };
const workspaces: Record<string, any> = { 'D:/alpha': { model: 'old-workspace-model' } };
let hold = false, release: (() => void) | undefined, failActivation = false, failReload = false;
let onlyProfile = false, callback = 0;
(window as any).__TAURI_INTERNALS__ = {
  transformCallback: () => ++callback,
  invoke: async (command: string, args: any = {}) => {
    if (command === 'gui_load_locale') return chinese;
    if (command === 'plugin:event|listen') return ++callback;
    if (command === 'plugin:event|unlisten') return;
    if (command === 'list_api_profiles') return structuredClone(onlyProfile ? [profiles[0]] : profiles);
    if (command === 'list_permission_presets' || command === 'list_prompt_templates') return [];
    if (command === 'get_permission_preset' || command === 'get_session_permission_state') return null;
    if (command === 'list_slash_commands') return [];
    if (command === 'get_settings_config') {
      calls.push({ command, workspace: args.workingDirectory });
      if (failReload) { failReload = false; throw Error('fixture reload failed'); }
      const workspace = args.workingDirectory || 'D:/alpha';
      return { config: { ...user, ...workspaces[workspace], working_directory: workspace }, workspace, sources: [] };
    }
    if (command === 'get_runtime_projection') return { skills: [], agents: [], permission_rules: [] };
    if (command === 'activate_api_profile') {
      calls.push({ command, ...args });
      if (hold) { hold = false; await new Promise<void>(resolve => { release = resolve; }); }
      if (failActivation) { failActivation = false; throw Error('fixture activation failed'); }
      const profile = profiles.find(item => item.id === args.id)!;
      const { id, name, kind, enabled, models, ...api } = profile;
      Object.assign(user, api);
      // Mimic the real scope split: credentials in user settings, layered API
      // fields in the captured workspace so an old model cannot shadow them.
      if (args.scope === 'workspace') Object.assign(workspaces[args.workingDirectory] ||= {}, { model: api.model, max_tokens: api.max_tokens, timeout_ms: api.timeout_ms });
      return { ...user, ...workspaces[args.workingDirectory] };
    }
    if (command === 'patch_settings') {
      calls.push({ command, ...args });
      Object.assign(args.scope === 'user' ? user : workspaces[args.workingDirectory] ||= {}, args.updates);
      return { path: 'fixture-settings', application: 'next_query' };
    }
    return null;
  },
};
(window as any).__TAURI_EVENT_PLUGIN_INTERNALS__ = { unregisterListener: () => {} };
await useConfigStore.getState().loadConfig('D:/alpha');
await initializeI18n();
const session = { id: 'alpha-session', title: 'fixture', working_directory: 'D:/alpha' } as any;
useSessionStore.setState({ currentSession: session });
useMessageStore.setState({ sendMessage: async (...args: any[]) => { sent.push(args); }, isQuerying: false });
let remount: () => void;
function Harness() {
  const [revision, setRevision] = useState(0);
  remount = () => setRevision(value => value + 1);
  return <InputComposer key={revision} />;
}
(window as any).profileTest = {
  calls, sent,
  ready: () => Boolean(document.querySelector('.api-model-picker')),
  config: () => useConfigStore.getState().config,
  state: () => ({ workspace: useConfigStore.getState().settingsWorkspace, dirty: useConfigStore.getState().dirty, toasts: useUIStore.getState().toasts, workspaces, user }),
  hold: () => { hold = true; },
  release: () => { const done = release; release = undefined; done?.(); },
  held: () => Boolean(release),
  failActivation: () => { failActivation = true; },
  failReload: () => { failReload = true; },
  draft: () => useConfigStore.getState().updateConfig({ provider: 'obsolete-provider', model: 'obsolete-model', theme: 'light' }),
  remount: async () => { await useConfigStore.getState().loadConfig(); remount(); },
  switchWorkspace: async () => {
    useSessionStore.setState({ currentSession: { ...session, id: 'beta-session', working_directory: 'D:/beta' } });
    await useConfigStore.getState().loadConfig('D:/beta');
  },
  resetSingle: async () => {
    onlyProfile = true;
    user.api_key = ''; user.model = 'alpha-default';
    await useConfigStore.getState().loadConfig('D:/single');
    remount();
  },
};
createRoot(document.getElementById('root')!).render(<Harness />);
