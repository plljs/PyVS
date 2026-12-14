import { useCallback, useEffect, useRef, useState } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import { ChevronRight, UserRound } from 'lucide-react';
import { useI18n } from '../../i18n';
import { ACCOUNT_CHANGED_EVENT } from '../../utils/accountEvents';

interface BubbleState {
  loggedIn: boolean;
  username: string;
  nickname: string | null;
  avatar: string | null;
}

const LOGGED_OUT: BubbleState = { loggedIn: false, username: '', nickname: null, avatar: null };
const PALETTE = ['#3b82f6', '#10b981', '#f59e0b', '#ef4444', '#8b5cf6', '#ec4899', '#14b8a6', '#6366f1'];

function colorFor(name: string): string {
  let h = 0;
  for (const ch of name) h = (h * 31 + ch.codePointAt(0)!) >>> 0;
  return PALETTE[h % PALETTE.length];
}

function Avatar({ state, size }: { state: BubbleState; size: number }) {
  const name = state.nickname?.trim() || state.username;
  const box = {
    width: size,
    height: size,
    fontSize: Math.round(size * 0.45),
  };
  if (!state.loggedIn) {
    return (
      <span
        className="inline-flex shrink-0 items-center justify-center rounded-full"
        style={{ ...box, backgroundColor: 'color-mix(in srgb, var(--color-text-secondary) 22%, transparent)', color: 'var(--color-text-secondary)' }}
      >
        <UserRound style={{ width: size * 0.6, height: size * 0.6 }} />
      </span>
    );
  }
  if (state.avatar) {
    return <img src={state.avatar} alt="" className="shrink-0 rounded-full object-cover" style={box} />;
  }
  return (
    <span
      className="inline-flex shrink-0 items-center justify-center rounded-full font-semibold text-white"
      style={{ ...box, backgroundColor: colorFor(name) }}
    >
      {(Array.from(name)[0] ?? '?').toUpperCase()}
    </span>
  );
}

/** 侧栏用户登录气泡:已登录显示头像+昵称,未登录显示"登录"。点击由父组件打开账号弹窗。 */
export function AccountBubble({
  collapsed = false,
  onClick,
}: {
  collapsed?: boolean;
  onClick: () => void;
}) {
  const { t } = useI18n();
  const [state, setState] = useState<BubbleState>(LOGGED_OUT);
  const mounted = useRef(true);
  const request = useRef(0);

  const refresh = useCallback(async () => {
    const version = ++request.current;
    const current = () => mounted.current && version === request.current;
    try {
      const st = await invoke<{ logged_in: boolean; username: string | null }>('account_status', { server: null });
      if (!current()) return;
      if (!st.logged_in) {
        setState(LOGGED_OUT);
        return;
      }
      const username = st.username ?? '';
      setState((prev) => (prev.loggedIn && prev.username === username ? prev : { loggedIn: true, username, nickname: null, avatar: null }));
      try {
        const local = await invoke<{ nickname: string | null; avatar: string | null } | null>('account_cached_profile');
        if (!current()) return;
        if (local) setState({ loggedIn: true, username, nickname: local.nickname, avatar: local.avatar });
      } catch { /* A missing cache never blocks online synchronization. */ }
      if (!current()) return;
      try {
        const p = await invoke<{ nickname: string | null; avatar: string | null }>('account_profile');
        if (current()) setState({ loggedIn: true, username, nickname: p.nickname, avatar: p.avatar });
      } catch {
        /* 资料取不到时仍显示用户名 */
      }
    } catch {
      if (current()) setState(LOGGED_OUT);
    }
  }, []);

  useEffect(() => {
    mounted.current = true;
    void refresh();
    const onChanged = () => void refresh();
    window.addEventListener(ACCOUNT_CHANGED_EVENT, onChanged);
    let disposed = false;
    let stop: (() => void) | undefined;
    void listen('account-session-expired', () => void refresh())
      .then((fn) => {
        if (disposed) fn();
        else stop = fn;
      })
      .catch(() => {});
    return () => {
      mounted.current = false;
      request.current++;
      disposed = true;
      window.removeEventListener(ACCOUNT_CHANGED_EVENT, onChanged);
      stop?.();
    };
  }, [refresh]);

  const label = state.loggedIn ? state.nickname?.trim() || state.username : t('sidebar.accountLogin');

  if (collapsed) {
    return (
      <button type="button" onClick={onClick} className="ui-icon-button" title={label} aria-label={label}>
        <Avatar state={state} size={24} />
      </button>
    );
  }

  return (
    <button
      type="button"
      onClick={onClick}
      title={label}
      aria-label={label}
      className="glass-button flex w-full items-center gap-2.5 rounded-full py-1.5 pl-1.5 pr-3 text-left transition-all"
      style={{ color: 'var(--color-text-primary)' }}
    >
      <Avatar state={state} size={32} />
      <span className="min-w-0 flex-1 truncate text-sm font-medium">{label}</span>
      <ChevronRight className="h-4 w-4 shrink-0" style={{ color: 'var(--color-text-secondary)' }} />
    </button>
  );
}
