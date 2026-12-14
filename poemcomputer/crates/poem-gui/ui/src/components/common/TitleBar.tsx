import { useEffect, useState } from 'react';
import { Maximize2, Minus, Settings, Square, Store, X } from 'lucide-react';
import { getCurrentWindow } from '@tauri-apps/api/window';
import { useSessionStore } from '../../stores/useSessionStore';
import { useMessageStore } from '../../stores/useMessageStore';
import { useUIStore } from '../../stores/useUIStore';
import { useI18n } from '../../i18n';
import { writeClipboardText } from '../../services/clipboardService';
import { SearchBar } from './SearchBar';

function isTauriRuntime() {
  return typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window;
}

async function withWindow(action: (appWindow: ReturnType<typeof getCurrentWindow>) => Promise<void>) {
  if (!isTauriRuntime()) return;
  try {
    await action(getCurrentWindow());
  } catch (error) {
    console.error('Window action failed:', error);
  }
}

export function TitleBar() {
  const currentSession = useSessionStore((state) => state.currentSession);
  const messages = useMessageStore((state) => state.messages);
  const { openSettings, addToast } = useUIStore();
  const { t } = useI18n();
  const [isMaximized, setIsMaximized] = useState(false);
  const sessionTitle = currentSession?.title || t('conversation.newSession');

  useEffect(() => {
    if (!isTauriRuntime()) return;
    const appWindow = getCurrentWindow();
    let unlistenResize: (() => void) | undefined;
    let unlistenFocus: (() => void) | undefined;

    const syncMaximized = async () => {
      try {
        setIsMaximized(await appWindow.isMaximized());
      } catch {
        setIsMaximized(false);
      }
    };

    syncMaximized();
    appWindow.onResized(syncMaximized).then((unlisten) => {
      unlistenResize = unlisten;
    });
    appWindow.onFocusChanged(syncMaximized).then((unlisten) => {
      unlistenFocus = unlisten;
    });

    return () => {
      unlistenResize?.();
      unlistenFocus?.();
    };
  }, []);

  const startDrag = async (event: React.PointerEvent<HTMLDivElement>) => {
    if (event.button !== 0) return;
    const target = event.target as HTMLElement;
    if (target.closest('button,[data-titlebar-no-drag="true"]')) return;
    await withWindow((appWindow) => appWindow.startDragging());
  };

  const toggleMaximize = async () => {
    await withWindow(async (appWindow) => {
      await appWindow.toggleMaximize();
      setIsMaximized(await appWindow.isMaximized());
    });
  };

  const copySessionPath = async (event: React.MouseEvent<HTMLDivElement>) => {
    event.stopPropagation();
    const pathFromMessages = extractLatestWindowsPathFromMessages(messages);
    const pathFromTitle = extractWindowsPath(sessionTitle);
    const text = pathFromMessages || pathFromTitle || sessionTitle.trim();
    if (!text) return;
    try {
      await writeClipboardText(text);
      addToast({ type: 'success', message: pathFromMessages || pathFromTitle ? t('gui.titleBar.pathCopied') : t('gui.titleBar.titleCopied') });
    } catch (error) {
      console.error('Copy titlebar path failed:', error);
      addToast({ type: 'error', message: t('gui.clipboardFailed') });
    }
  };

  return (
    <header className="app-titlebar glass-bar" onPointerDown={startDrag} onDoubleClick={toggleMaximize}>
      <div className="flex h-full min-w-0 flex-1 items-center gap-2.5 px-2.5">
        <div className="titlebar-brand" aria-hidden="true">
          P
        </div>
        <div className="min-w-0">
          <div className="truncate text-[14px] font-medium leading-5" style={{ color: 'var(--color-text-primary)' }}>
            PoemAI
          </div>
          <div
            data-titlebar-no-drag="true"
            className="truncate text-[12px] leading-4 cursor-pointer select-text"
            onClick={copySessionPath}
            onPointerDown={(event) => event.stopPropagation()}
            onDoubleClick={(event) => event.stopPropagation()}
            title={t('gui.titleBar.copyPathHint')}
            style={{ color: 'var(--color-text-secondary)' }}
          >
            {sessionTitle}
          </div>
        </div>
      </div>

      <div className="flex h-full min-w-[240px] flex-[1.35] items-center justify-center px-4">
        <SearchBar className="w-full max-w-[560px]" />
      </div>

      <div className="flex h-full flex-1 items-center justify-end">
        <button className="titlebar-tool" onClick={() => openSettings('plugins')} title={t('plugins.marketplace.open')} type="button">
          <Store className="h-[18px] w-[18px]" />
        </button>
        <button className="titlebar-tool" onClick={() => openSettings()} title={t('settings.title')} type="button">
          <Settings className="h-[18px] w-[18px]" />
        </button>
        <button
          className="window-control"
          onClick={() => withWindow((appWindow) => appWindow.minimize())}
          title={t('window.minimize')}
          type="button"
        >
          <Minus className="h-[18px] w-[18px]" />
        </button>
        <button className="window-control" onClick={toggleMaximize} title={isMaximized ? t('window.restore') : t('window.maximize')} type="button">
          {isMaximized ? <Square className="h-4 w-4" /> : <Maximize2 className="h-4 w-4" />}
        </button>
<button
          className="window-control window-control-close"
          onClick={async () => {
            if (!isTauriRuntime()) {
              try { window.close(); } catch {}
              return;
            }
            // 关闭窗口时走后端 CloseRequested → 隐藏到托盘，保持后台运行
            await withWindow(async (appWindow) => { await appWindow.close(); }).catch(() => {
              // 兼容：若关闭被阻止则直接隐藏
              withWindow(async (appWindow) => { await appWindow.hide(); });
            });
          }}
          title={t('window.close')}
          type="button"
        >
          <X className="h-[18px] w-[18px]" />
        </button>
      </div>
    </header>
  );
}

function extractWindowsPath(text: string): string | null {
  const matches = text.match(/[A-Za-z]:\\[^\r\n"'<>|?*]+/g);
  if (!matches?.length) return null;
  return cleanupWindowsPath(matches[matches.length - 1]);
}

function extractLatestWindowsPathFromMessages(messages: Array<{ content?: string; thinking?: string }>): string | null {
  for (let index = messages.length - 1; index >= 0; index -= 1) {
    const message = messages[index];
    const path = extractWindowsPath(message.content || '') || extractWindowsPath(message.thinking || '');
    if (path && !path.includes('...')) {
      return path;
    }
  }
  return null;
}

function cleanupWindowsPath(path: string): string {
  return path
    .replace(/\.{3,}$/, '')
    .replace(/[，。；;,.!！）)\]}】]+$/, '')
    .trim();
}
