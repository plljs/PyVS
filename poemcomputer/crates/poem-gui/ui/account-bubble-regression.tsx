import { createRoot } from 'react-dom/client';
import { AccountBubble } from './src/components/common/AccountBubble';
import './src/index.css';

const PNG = 'data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAgAAAAICAIAAABLbSncAAAAFklEQVR4nGP4z8DwnxLMMGrAqAFgAAAFUrAR0XBzZAAAAABJRU5ErkJggg==';
const mode = new URLSearchParams(location.search).get('m') ?? '';
const states: Record<string, { logged: boolean; username: string; nickname: string | null; avatar: string | null }> = {
  nick: { logged: true, username: 'alice', nickname: '小明同学的超长昵称用来测试省略号', avatar: PNG },
  nonick: { logged: true, username: 'bob', nickname: null, avatar: null },
  out: { logged: false, username: '', nickname: null, avatar: null },
};
(window as any).__TAURI_INTERNALS__ = {
  transformCallback: () => 1,
  invoke: async (command: string) => {
    const s = states[mode];
    if (command === 'account_status') return { logged_in: s.logged, username: s.logged ? s.username : null, server: 'http://x:1', default_server: 'http://x:1', two_factor_required: false, registration_enabled: true };
    if (command === 'account_profile') return { username: s.username, nickname: s.nickname, avatar: s.avatar, phone: null, email: null, totpEnabled: false, createdAt: 1, lastLoginAt: 1, deviceId: 'd' };
    if (command.startsWith('plugin:event')) return 1;
    return null;
  },
};
function Cell({ m, collapsed }: { m: string; collapsed?: boolean }) {
  return <div className="glass-panel rounded-2xl" style={{ width: collapsed ? 56 : 240, padding: 8 }}><AccountBubble collapsed={collapsed} onClick={() => {}} /></div>;
}
createRoot(document.getElementById('root')!).render(
  <main style={{ padding: 24, minHeight: '100vh', background: '#203147', display: 'flex', gap: 16, alignItems: 'flex-start' }}>
    <Cell m={mode} /><Cell m={mode} collapsed />
  </main>,
);
