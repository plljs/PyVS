import { InstalledPluginDialogs, useInstalledPluginContributions } from './components/plugins/InstalledPluginHost';
import { useMessageStore } from './stores/useMessageStore';
import { applyAppearance } from './utils/appearance';
import { useEffect } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { getCurrentWindow } from '@tauri-apps/api/window';
import { listen } from '@tauri-apps/api/event';
import { MainLayout } from './components/layout/MainLayout';
import { ToastContainer } from './components/common/ToastContainer';
import { ContextMenu } from './components/common/ContextMenu';
import { RewindDialog } from './components/common/RewindDialog';
import { AboutModal } from './components/common/AboutModal';
import { useConfigStore } from './stores/useConfigStore';
import { useSessionStore } from './stores/useSessionStore';
import { useUIStore, type SettingsTab } from './stores/useUIStore';
import { usePanelStore } from './stores/usePanelStore';
import { usePanelStreaming } from './hooks/usePanelStreaming';
import { useKeyboardShortcuts, SHORTCUTS } from './hooks/useKeyboardShortcuts';
import { applyTheme } from './utils/theme';
import { useI18n } from './i18n';
import { startAppUpdateChecks } from './stores/useAppUpdateStore';

// 读取 URL 上的 ?panel=&session= 参数：拖出到新窗口时由后端注入。
const detachedParams = new URLSearchParams(window.location.search);
const DETACHED_PANEL_ID = detachedParams.get('panel');
const DETACHED_SESSION_ID = detachedParams.get('session');
const IS_DETACHED_WINDOW = Boolean(DETACHED_PANEL_ID && DETACHED_SESSION_ID);

function App() {
  useEffect(() => { if (!IS_DETACHED_WINDOW) return startAppUpdateChecks(); return undefined; }, []);
  const { config, loadConfig } = useConfigStore();
  const { loadSessions } = useSessionStore();
  const currentSessionId = useSessionStore((state) => state.currentSession?.id);
  const currentWorkingDirectory = useSessionStore(state => state.currentSession?.working_directory);
  const toggleSidebar = useUIStore((state) => state.toggleSidebar);
  const openSettings = useUIStore((state) => state.openSettings);
  const showAboutDialog = useUIStore((state) => state.showAboutDialog);
  const closeAboutDialog = useUIStore((state) => state.closeAboutDialog);
  const { t } = useI18n();
  useEffect(() => {
    if (!config?.language) return;
    void invoke('gui_set_locale', { locale: config.language }).catch(error => console.warn('[i18n] native language update failed', error));
  }, [config?.language]);

  // 分离窗口初始化：仅显示被拖出的那一个会话面板，不加载会话列表。
// 新窗口是全新的 store，只含 panel-1，因此把拖出时的会话绑定到 panel-1，
// 而不是沿用原窗口里那个临时 panelId（它在新窗口中并不存在）。
useEffect(() => {
  if (!IS_DETACHED_WINDOW) return;
  const store = usePanelStore.getState();
  store.setDetachedWindow(true);
  store.setPanelSession('panel-1', DETACHED_SESSION_ID!).catch(() => {
    /* 会话消息稍后由事件流补齐 */
  });
  // eslint-disable-next-line react-hooks/exhaustive-deps
}, []);

  // 分离窗口按 ESC 关闭自身（主窗口不受影响）。
  useEffect(() => {
    let refreshing = false;
    let lastRefreshAt = 0;
    const refreshSharedState = async () => {
      if (refreshing || document.visibilityState === 'hidden' || useUIStore.getState().showSettings) return;
      // focus 与 visibilitychange 通常同时触发；每次刷新都会重读磁盘配置并切换面板会话，
      // 必须节流，否则切换窗口时会连续多次全量加载配置导致界面卡顿。
      const now = Date.now();
      if (now - lastRefreshAt < 10_000) return;
      lastRefreshAt = now;
      if (useMessageStore.getState().isQuerying || usePanelStore.getState().panels.some(panel => panel.isQuerying)) return;
      refreshing = true;
      try {
        if (!useConfigStore.getState().saving) await useConfigStore.getState().loadConfig();
        await useSessionStore.getState().refreshSessions();
        const panel = usePanelStore.getState().panels.find(
          (entry) => entry.id === usePanelStore.getState().activePanelId,
        );
        if (panel?.sessionId && !panel.isQuerying && !useMessageStore.getState().isQuerying) {
          await usePanelStore.getState().setPanelSession(panel.id, panel.sessionId);
        }
      } catch (error) {
        console.warn('[shared-state] refresh failed', error);
      } finally { refreshing = false; }
    };
    const onVisible = () => { if (document.visibilityState === 'visible') void refreshSharedState(); };
    const sessionTimer = window.setInterval(() => {
      if (document.visibilityState === 'visible' && !useUIStore.getState().showSettings) void useSessionStore.getState().refreshSessions();
    }, 15000);
    window.addEventListener('focus', onVisible);
    document.addEventListener('visibilitychange', onVisible);
    return () => {
      window.clearInterval(sessionTimer);
      window.removeEventListener('focus', onVisible);
      document.removeEventListener('visibilitychange', onVisible);
    };
  }, []);

  useEffect(() => {
    if (!IS_DETACHED_WINDOW) return;
    const handleKeyDown = (e: KeyboardEvent) => {
      if (e.key === 'Escape') getCurrentWindow().close().catch(() => window.close());
    };
    window.addEventListener('keydown', handleKeyDown);
    return () => window.removeEventListener('keydown', handleKeyDown);
  }, []);

  // 会话 store 与面板 store 独立初始化。会话加载/新建后，确保当前会话
  // 绑定到一个标签；启动时优先复用默认的空白面板。
  useEffect(() => {
    if (IS_DETACHED_WINDOW || !currentSessionId) return;
    void usePanelStore.getState().ensurePanelForSession(currentSessionId);
  }, [currentSessionId]);

  useEffect(() => {
    if (!currentWorkingDirectory) return;
    void loadConfig(currentWorkingDirectory).catch(error => console.warn('Failed to load selected workspace settings', error));
  }, [currentSessionId, currentWorkingDirectory, loadConfig]);

  // 监听后端托盘菜单事件：设置 / 关于。
  useEffect(() => {
    if (IS_DETACHED_WINDOW) return;
    const flush = () => {
      usePanelStore.getState().snapshotActive();
      const sessionIds = [...new Set(usePanelStore.getState().panels
        .map((panel) => panel.sessionId)
        .filter((id): id is string => Boolean(id)))];
      void Promise.all(sessionIds.map((sessionId) => invoke('flush_session', { sessionId }))).catch((error) => {
        console.warn('[session-store] flush before hide failed', error);
      });
    };
    const handleVisibilityChange = () => {
      if (document.visibilityState === 'hidden') flush();
    };
    document.addEventListener('visibilitychange', handleVisibilityChange);
    window.addEventListener('pagehide', flush);
    return () => {
      document.removeEventListener('visibilitychange', handleVisibilityChange);
      window.removeEventListener('pagehide', flush);
    };
  }, []);

  useEffect(() => {
    if (IS_DETACHED_WINDOW) return;
    let unSettings: (() => void) | null = null;
    let unAbout: (() => void) | null = null;
    const setup = async () => {
      unSettings = await listen<{tab?: SettingsTab}>('open-settings-modal', event => {
        useUIStore.getState().openSettings(event.payload?.tab);
      });
      unAbout = await listen('show-about-modal', () => {
        useUIStore.getState().openAboutDialog();
      });
    };
    setup();
    return () => { unSettings?.(); unAbout?.(); };
  }, []);

  useEffect(() => {
    let disposed = false;
    let unlisten: (() => void) | undefined;
    void listen<string>('session-deleted', event => {
      void useSessionStore.getState().invalidateDeletedSession(event.payload)
        .catch(error => console.error('Failed to invalidate deleted session', error));
    }).then(stop => { if (disposed) stop(); else unlisten = stop; });
    return () => { disposed = true; unlisten?.(); };
  }, []);

  // A plugin appended a message (chat.append): reload the open session so it shows immediately.
  useEffect(() => {
    let disposed = false;
    let unlisten: (() => void) | undefined;
    let pending = false;
    const reload = () => {
      // loadMessages is skipped while a reply streams; retry once it ends so nothing stays hidden.
      if (useMessageStore.getState().isQuerying) { pending = true; return; }
      pending = false;
      void useMessageStore.getState().loadMessages().catch(error => console.warn('Failed to reload messages', error));
    };
    const stopWatching = useMessageStore.subscribe(state => { if (pending && !state.isQuerying) reload(); });
    void listen<{ sessionId?: string }>('session-messages-changed', event => {
      if (event.payload?.sessionId && useSessionStore.getState().currentSession?.id === event.payload.sessionId) reload();
    }).then(stop => { if (disposed) stop(); else unlisten = stop; });
    return () => { disposed = true; unlisten?.(); stopWatching(); };
  }, []);

  // 监听后端拖出事件（备用通道）：主窗口收到后将对应面板标记 detached。
  useEffect(() => {
    let unlisten: (() => void) | null = null;
    const setup = async () => {
      unlisten = await listen<{ panelId: string }>('panel-detached-initial', (event) => {
        if (event.payload?.panelId) usePanelStore.getState().setPanelDetached(event.payload.panelId);
      });
    };
    setup();
    return () => { unlisten?.(); };
  }, []);

  // 监听离线窗口请求恢复会话到主窗口：当用户把标签页拖回主窗口时触发。
  useEffect(() => {
    let unlisten: (() => void) | null = null;
    const setup = async () => {
      unlisten = await listen<{ sessionId: string; panelId: string }>('session-reattach', (event) => {
        const { sessionId } = event.payload;
        if (sessionId) usePanelStore.getState().openSession(sessionId);
      });
    };
    setup();
    return () => { unlisten?.(); };
  }, []);

  useEffect(() => {
    let cancelled = false;
    const initialize = async () => {
      try {
        await invoke('init_gui', { workingDirectory: null });
      } catch (error) {
        console.error('Failed to initialize GUI runtime:', error);
      }
      if (cancelled) return;
      // 配置和会话列表互不依赖，并行加载而不是排队，启动等待取两者中较慢的一个而不是相加。
      // 主窗口才加载会话列表；分离窗口保持单会话视图，不抢占全局会话列表。
      try {
        await Promise.all([
          loadConfig().catch(() => undefined),
          IS_DETACHED_WINDOW ? Promise.resolve() : loadSessions(),
        ]);
      } finally {
        // 通知启动页：内容已经就绪（成功或失败都要发，不能让启动页一直挡着界面）。
        window.dispatchEvent(new Event('poemai:app-ready'));
      }
    };
    initialize();
    return () => {
      cancelled = true;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  useEffect(() => {
    applyTheme(config?.theme);
    applyAppearance(config?.appearance);
  }, [config?.theme, config?.appearance]);

  useEffect(() => {
    const media = window.matchMedia?.('(prefers-color-scheme: dark)');
    if (!media) return;
    const listener = () => {
      if (!config?.theme || config.theme === 'system') {
        applyTheme('system');
        applyAppearance(config?.appearance);
      }
    };
    media.addEventListener('change', listener);
    return () => media.removeEventListener('change', listener);
  }, [config?.theme]);

  useEffect(() => {
    const observer = new MutationObserver(() => applyAppearance(useConfigStore.getState().config?.appearance));
    observer.observe(document.documentElement, { attributes: true, attributeFilter: ['data-theme'] });
    return () => observer.disconnect();
  }, []);

  useEffect(() => {
    const media = window.matchMedia?.('(prefers-reduced-motion: reduce)');
    const listener = () => applyAppearance(useConfigStore.getState().config?.appearance);
    media?.addEventListener('change', listener);
    return () => media?.removeEventListener('change', listener);
  }, []);

  // Phase 2: 挂载流式响应 hook (替代原来的重复监听器)
  // useStreamingResponse disabled in favor of usePanelStreaming.
  usePanelStreaming();

  // 快捷键注册
  useInstalledPluginContributions();

  useKeyboardShortcuts([
    { ...SHORTCUTS.TOGGLE_SIDEBAR, action: toggleSidebar },
    { ...SHORTCUTS.TOGGLE_SETTINGS, action: openSettings },
    { key: 'n', ctrl: true, action: () => {
      void usePanelStore.getState().createSessionAndBindPanel();
    }, description: t('shortcut.newSession') },
  ]);

  return (
    <>
      <MainLayout />
      <ContextMenu />
      <RewindDialog />
      <ToastContainer />
      <InstalledPluginDialogs />
      {showAboutDialog && <AboutModal onClose={closeAboutDialog} />}
    </>
  );
}

export default App;
