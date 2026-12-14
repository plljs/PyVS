import React from 'react';
import ReactDOM from 'react-dom/client';
import App from './src/App';
import './src/index.css';
import { initializeI18n } from './src/i18n';
import { AppErrorBoundary } from './src/components/common/AppErrorBoundary';
import chinese from './src/locales/zh-CN.json';
const callbacks = new Map<number, Function>(); let cb = 0;
const svg = '<svg xmlns="http://www.w3.org/2000/svg" width="120" height="44" viewBox="0,0,120,44"><path fill="#3a9" d="M10 30L20 10L30 30Z"/></svg>';
(window as any).calls = [] as string[]; (window as any).unhandled = [] as string[];
const cfg = { working_directory: 'D:/x', language: 'zh-CN', theme: 'dark', agents: [], skills: [] };
(window as any).__TAURI_EVENT_PLUGIN_INTERNALS__ = { unregisterListener: () => {} };
(window as any).__TAURI_INTERNALS__ = {
  metadata: { currentWindow: { label: 'main' }, currentWebview: { label: 'main', windowLabel: 'main' } },
  transformCallback: (f: Function) => { callbacks.set(++cb, f); return cb; },
  invoke: async (command: string, args: any) => {
    (window as any).calls.push(command);
    if (command === 'plugin:event|listen') return args.handler;
    if (command === 'plugin:event|unlisten') return;
    if (command === 'gui_load_locale') return chinese;
    if (command === 'get_settings_config') return { config: cfg };
    if (command === 'list_sessions') return [];
    if (command === 'get_all_agent_status') return [];
    if (command === 'account_status') return { logged_in: false, username: null, server: 'http://x:1', default_server: 'http://x:1', two_factor_required: false, registration_enabled: true };
    if (command === 'account_captcha') return { id: 'c1', svg };
    return null;
  },
};
window.addEventListener('unhandledrejection', e => (window as any).unhandled.push(String(e.reason?.stack || e.reason).slice(0, 300)));
window.addEventListener('error', e => (window as any).unhandled.push('ERR ' + (e.message || '') + ' ' + String(e.error?.stack || '').slice(0, 300)));
void initializeI18n().then(() => ReactDOM.createRoot(document.getElementById('root')!).render(<React.StrictMode><AppErrorBoundary><App /></AppErrorBoundary></React.StrictMode>));
