import React from 'react';
import {createRoot} from 'react-dom/client';
import {Sidebar} from './src/components/sidebar/Sidebar';
import {useConfigStore} from './src/stores/useConfigStore';
import chinese from './src/locales/zh-CN.json';
import './src/index.css';
const logged = location.search.includes('logged');
const callbacks = new Map<number, Function>(); let cb = 0;
const svg = '<svg xmlns="http://www.w3.org/2000/svg" width="120" height="44" viewBox="0,0,120,44"><path fill="#3a9" d="M10 30L20 10L30 30Z"/></svg>';
(window as any).calls = [] as string[];
(window as any).__TAURI_INTERNALS__ = {
  transformCallback: (f: Function) => { callbacks.set(++cb, f); return cb; },
  invoke: async (command: string, args: any) => {
    (window as any).calls.push(command);
    if (command === 'plugin:event|listen') return args.handler;
    if (command === 'plugin:event|unlisten') return;
    if (command === 'gui_load_locale') return chinese;
    if (command === 'list_sessions') return [];
    if (command === 'get_all_agent_status') return [];
    if (command === 'account_status') return { logged_in: logged, username: logged ? 'alice' : null, server: 'http://x:1', default_server: 'http://x:1', two_factor_required: false, registration_enabled: true };
    if (command === 'account_captcha') return { id: 'c1', svg };
    if (command === 'account_profile') return { username: 'alice', nickname: '小明', avatar: null, phone: null, email: 'a@b.com', totpEnabled: false, createdAt: 1730000000000, lastLoginAt: 1730000000000, deviceId: 'd' };
    if (command === 'account_devices') return { devices: [] };
    return null;
  },
};
useConfigStore.setState({ config: { working_directory: 'D:/x', language: 'zh-CN', theme: 'dark', agents: [], skills: [] } as any });
createRoot(document.getElementById('test-root')!).render(<div style={{display:'flex',height:'100vh'}}><div style={{width:280}}><Sidebar/></div><main style={{flex:1}}>main</main></div>);
