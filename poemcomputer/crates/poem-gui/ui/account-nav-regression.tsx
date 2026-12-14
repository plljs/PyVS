import { useCallback, useState } from 'react';
import { createRoot } from 'react-dom/client';
import { MobilePairDialog } from './src/components/common/MobilePairDialog';
import { initializeI18n } from './src/i18n';
import { useConfigStore } from './src/stores/useConfigStore';
import chinese from './src/locales/zh-CN.json';
import './src/index.css';

// 账号面板多级目录的回归页：中文语言包 + 假的 Tauri 后端，记录每次 invoke 的命令名。
const svg = '<svg xmlns="http://www.w3.org/2000/svg" width="120" height="44" viewBox="0,0,120,44"><path fill="#3a9" d="M10 30L20 10L30 30Z"/></svg>';
(window as any).calls = [] as string[];
(window as any).dialogClosed = 0;
(window as any).__TAURI_EVENT_PLUGIN_INTERNALS__ = { unregisterListener: () => {} };
(window as any).__TAURI_INTERNALS__ = {
  transformCallback: () => 1,
  invoke: async (command: string) => {
    (window as any).calls.push(command);
    if (command === 'gui_load_locale') return chinese;
    if (command === 'account_status') return { logged_in: location.search.includes('out') ? false : true, username: 'alice', server: 'https://www.poemai.top:27197', default_server: 'https://www.poemai.top:27197', two_factor_required: false, registration_enabled: true };
    if (command === 'account_captcha') return { id: 'c1', svg };
    if (command === 'account_profile') return { username: 'alice', nickname: '小明', avatar: null, phone: null, email: 'a@b.com', emailVerified: true, totpEnabled: false, createdAt: 1730000000000, lastLoginAt: 1730000000000, deviceId: 'd' };
    if (command === 'account_devices') return { devices: [{ id: 1, name: 'WIN-PC', platform: 'windows', ip: '1.2.3.4', lastLoginAt: 1730000000000, lastSeenAt: 1730000000000, createdAt: 1730000000000, current: true }] };
    if (command === 'account_sync_status') return { state: 'idle', profileCount: 0, lastSyncAt: null, message: null };
    if (command.startsWith('plugin:event')) return 1;
    return null;
  },
};

function Fixture() {
  const [open, setOpen] = useState(true);
  const close = useCallback(() => { (window as any).dialogClosed += 1; setOpen(false); }, []);
  return <main style={{ padding: 40, minHeight: '100vh', background: '#203147' }}>{open && <MobilePairDialog onClose={close} />}</main>;
}

useConfigStore.setState({ config: { language: 'zh-CN', theme: 'dark' } as any });
void initializeI18n('zh-CN').then(() => {
  createRoot(document.getElementById('root')!).render(<Fixture />);
});
