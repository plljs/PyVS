import {useCallback,useState} from 'react';
import {createRoot} from 'react-dom/client';
import {MobilePairDialog} from './src/components/common/MobilePairDialog';
import './src/index.css';
const logged = location.search.includes('logged');
const svg = '<svg xmlns="http://www.w3.org/2000/svg" width="120" height="44" viewBox="0,0,120,44"><path fill="#3a9" d="M10 30L20 10L30 30Z"/></svg>';
(window as any).__TAURI_INTERNALS__ = {
  transformCallback: () => 1,
  invoke: async (command: string, args: any) => {
    (window as any).calls = ((window as any).calls || []).concat(command);
    if (command === 'account_status') return { logged_in: logged, username: logged ? 'alice' : null, server: 'http://x:1', default_server: 'http://x:1', two_factor_required: false, registration_enabled: true };
    if (command === 'account_captcha') return { id: 'c1', svg };
    if (command === 'account_profile') return { username: 'alice', nickname: '小明', avatar: null, phone: null, email: 'a@b.com', totpEnabled: false, createdAt: 1730000000000, lastLoginAt: 1730000000000, deviceId: 'd' };
    if (command === 'account_devices') return { devices: [{ id: 1, name: 'WIN-PC', platform: 'windows', ip: '1.2.3.4', lastLoginAt: 1730000000000, lastSeenAt: 1730000000000, createdAt: 1730000000000, current: true }] };
    if (command.startsWith('plugin:event')) return 1;
    return null;
  },
};
function Fixture() { const [open, setOpen] = useState(true); const close = useCallback(() => setOpen(false), []);
  const inSidebar = location.search.includes('sidebar');
  const dlg = open && <MobilePairDialog onClose={close} />;
  return <main style={{padding:40,minHeight:'100vh',background:'#203147'}}><button onClick={() => setOpen(true)}>open</button>
    {inSidebar ? <div className="glass-panel rounded-2xl" style={{width:260,height:500,overflow:'hidden',position:'relative'}}>sidebar{dlg}</div> : dlg}</main>; }
createRoot(document.getElementById('root')!).render(<Fixture />);
