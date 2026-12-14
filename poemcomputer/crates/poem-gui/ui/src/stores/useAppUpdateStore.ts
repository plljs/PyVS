import { create } from 'zustand';
import { check, type Update } from '@tauri-apps/plugin-updater';
import { relaunch } from '@tauri-apps/plugin-process';
import { useUIStore } from './useUIStore';

type Phase = 'idle' | 'checking' | 'available' | 'downloading' | 'ready' | 'installing' | 'latest' | 'error';
interface AppUpdateState {
  phase: Phase;
  version: string;
  notes: string;
  percent: number | null;
  message: string;
  autoDownload: boolean;
  autoCheck: boolean;
  setAutoDownload: (enabled: boolean) => void;
  setAutoCheck: (enabled: boolean) => void;
  checkNow: (quiet?: boolean) => Promise<void>;
  download: () => Promise<void>;
  install: () => Promise<void>;
}

let candidate: Update | null = null;
let lastAttempt = 0;
const busy = (phase: Phase) => ['checking', 'downloading', 'installing'].includes(phase);
function read(key: string, fallback: boolean) {
  try { const value = localStorage.getItem(key); return value === null ? fallback : value === 'true'; }
  catch { return fallback; }
}
function save(key: string, value: boolean) { try { localStorage.setItem(key, String(value)); } catch { /* session preference still applies */ } }

export const useAppUpdateStore = create<AppUpdateState>((set, get) => ({
  phase: 'idle', version: '', notes: '', percent: null, message: '',
  autoDownload: read('poem-update-auto-download', false),
  autoCheck: read('poem-update-auto-check', true),
  setAutoCheck: enabled => { save('poem-update-auto-check', enabled); set({autoCheck: enabled}); },
  setAutoDownload: enabled => {
    save('poem-update-auto-download', enabled); set({autoDownload: enabled});
    if (enabled && candidate && ['available', 'error'].includes(get().phase)) void get().download();
  },
  checkNow: async (quiet = false) => {
    if (busy(get().phase) || get().phase === 'ready') return;
    if (quiet && (!get().autoCheck || Date.now() - lastAttempt < 4 * 60 * 60 * 1000)) return;
    lastAttempt = Date.now();
    set({phase: 'checking', message: ''});
    try {
      const next = await check({timeout: 20000});
      const previousCandidate = candidate;
      candidate = next;
      if (previousCandidate && previousCandidate !== next) await previousCandidate.close().catch(() => {});
      set({phase: next ? 'available' : 'latest', version: next?.version || '', notes: next?.body || '', percent: null});
      if (next && quiet) useUIStore.getState().addToast({type: 'info', message: `发现新版本 ${next.version}`, duration: 10000,
        action: {label: '查看更新', onClick: () => useUIStore.getState().openAboutDialog()}});
      if (next && get().autoDownload) await get().download();
    } catch {
      set({phase: 'error', message: '检查更新失败，请检查网络后重试。'});
    }
  },
  download: async () => {
    if (!candidate || busy(get().phase) || get().phase === 'ready') return;
    set({phase: 'downloading', message: '', percent: null});
    let total = 0, downloaded = 0;
    try {
      await candidate.download(event => {
        if (event.event === 'Started') total = event.data.contentLength || 0;
        if (event.event === 'Progress') downloaded += event.data.chunkLength;
        set({percent: total ? Math.min(100, Math.round(downloaded / total * 100)) : null});
      }, {timeout: 15 * 60 * 1000});
      set({phase: 'ready', percent: 100});
      useUIStore.getState().addToast({type: 'success', message: '新版已下载并通过签名校验，可在关于页面安装。', duration: 10000,
        action: {label: '查看', onClick: () => useUIStore.getState().openAboutDialog()}});
    } catch {
      set({phase: 'error', message: '下载或签名校验失败，未安装任何文件。请重试或联系管理员。'});
    }
  },
  install: async () => {
    if (!candidate || get().phase !== 'ready') return;
    set({phase: 'installing', message: ''});
    try { await candidate.install(); await relaunch(); }
    catch { set({phase: 'ready', message: '安装未完成，请确认系统安装提示后重试。'}); }
  },
}));

export function startAppUpdateChecks() {
  void useAppUpdateStore.getState().checkNow(true);
  const timer = window.setInterval(() => void useAppUpdateStore.getState().checkNow(true), 15 * 60 * 1000);
  const onFocus = () => void useAppUpdateStore.getState().checkNow(true);
  window.addEventListener('focus', onFocus);
  return () => { clearInterval(timer); window.removeEventListener('focus', onFocus); };
}
