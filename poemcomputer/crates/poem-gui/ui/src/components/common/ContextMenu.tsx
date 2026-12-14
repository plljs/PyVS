import { currentLocale } from '../../i18n';
import { translateCurrent, useI18n as useLocaleRefresh } from "../../i18n";
import { invoke } from '@tauri-apps/api/core';
import { changedFileAction } from '../../services/fileActions';
import { useEffect, useMemo, useState } from 'react';
import type { ReactNode } from 'react';
import {
  Check,
  Clock,
  Copy,
  FilePlus,
  FolderOpen,
  Info,
  PanelLeftClose,
  PanelLeftOpen,
  RotateCcw,
  Scissors,
  Settings,
  TextCursorInput,
} from 'lucide-react';
import { useMessageStore } from '../../stores/useMessageStore';
import { usePanelStore } from '../../stores/usePanelStore';
import { Session, useSessionStore } from '../../stores/useSessionStore';
import { useConfigStore } from '../../stores/useConfigStore';
import { useUIStore } from '../../stores/useUIStore';
import { useI18n } from '../../i18n';
import { readClipboardTextWithPermission, writeClipboardText } from '../../services/clipboardService';
import { serializeMessageProcessForCopy } from '../../utils/messageSerialization';
import { WorkingDirectoryDialog } from './WorkingDirectoryDialog';
import { cleanWorkspacePath } from '../../utils/path';
import { formatInvokeError } from '../../utils/errors';

interface MenuState {
  x: number;
  y: number;
  target: HTMLElement | null;
  messageId: string | null;
  sessionId: string | null;
  hasSelection: boolean;
  editable: boolean;
  filePath: string | null;
  detailSessionId: string | null;
  detailKind: string | null;
  detailResourceId: string | null;
}

interface MenuItem {
  id: string;
  label: string;
  icon: ReactNode;
  action: () => void | Promise<void>;
  disabled?: boolean;
}

function isEditableTarget(target: EventTarget | null | undefined): target is HTMLInputElement | HTMLTextAreaElement {
  return target instanceof HTMLInputElement || target instanceof HTMLTextAreaElement;
}

function selectedText(target: EventTarget | null | undefined) {
  if (isEditableTarget(target)) {
    const start = target.selectionStart ?? 0;
    const end = target.selectionEnd ?? 0;
    return start === end ? '' : target.value.slice(start, end);
  }
  return window.getSelection()?.toString() || '';
}

async function writeClipboard(text: string) {
  await writeClipboardText(text);
}

async function copyFromContext(menu: MenuState, messages: ReturnType<typeof useMessageStore.getState>['messages']) {
  const selection = selectedText(menu.target);
  if (selection) {
    await writeClipboard(selection);
    return;
  }

  if (menu.messageId) {
    const message = messages.find((candidate) => candidate.id === menu.messageId);
    const text = primaryMessageText(message);
    if (text) {
      await writeClipboard(text);
      return;
    }
  }

  document.execCommand('copy');
}

async function copyThinkingFromContext(menu: MenuState, messages: ReturnType<typeof useMessageStore.getState>['messages'], language?: string) {
  if (!menu.messageId) return;
  const message = messages.find((candidate) => candidate.id === menu.messageId);
  const processText = message ? serializeMessageProcessForCopy(message, language) : '';
  if (processText) {
    await writeClipboard(processText);
  }
}

async function cutFromContext(menu: MenuState) {
  if (!isEditableTarget(menu.target)) return;
  const start = menu.target.selectionStart ?? 0;
  const end = menu.target.selectionEnd ?? 0;
  if (start === end) return;

  await writeClipboard(menu.target.value.slice(start, end));
  menu.target.focus();
  menu.target.setRangeText('', start, end, 'start');
  menu.target.dispatchEvent(new Event('input', { bubbles: true }));
}

async function pasteIntoContext(menu: MenuState) {
  if (!isEditableTarget(menu.target)) return;
  menu.target.focus();
  const text = await readClipboardTextWithPermission();
  if (text === null) return;
  const start = menu.target.selectionStart ?? menu.target.value.length;
  const end = menu.target.selectionEnd ?? menu.target.value.length;
  menu.target.setRangeText(text, start, end, 'end');
  menu.target.dispatchEvent(new Event('input', { bubbles: true }));
}

function selectAllFromContext(menu: MenuState) {
  if (isEditableTarget(menu.target)) {
    menu.target.focus();
    menu.target.select();
    return;
  }
  document.execCommand('selectAll');
}

export function ContextMenu() {
  useLocaleRefresh();
  const [menu, setMenu] = useState<MenuState | null>(null);
  const [detailSessionId, setDetailSessionId] = useState<string | null>(null);
  const [workingDirectorySessionId, setWorkingDirectorySessionId] = useState<string | null>(null);
  const sidebarCollapsed = useUIStore((state) => state.sidebarCollapsed);
  const toggleSidebar = useUIStore((state) => state.toggleSidebar);
  const openSettings = useUIStore((state) => state.openSettings);
  const sessions = useSessionStore((state) => state.sessions);
  const setSessionWorkingDirectory = useSessionStore((state) => state.setSessionWorkingDirectory);
  const config = useConfigStore((state) => state.config);
  const messages = useMessageStore((state) => state.messages);
  const regenerateMessage = useMessageStore((state) => state.regenerateMessage);
  const addToast = useUIStore((state) => state.addToast);
  const { t } = useI18n();

  useEffect(() => {
    const open = (event: MouseEvent) => {
      const target = event.target as HTMLElement | null;
      if (target?.closest('[data-native-context-menu="true"]')) return;

      event.preventDefault();
      const width = 226;
      const estimatedHeight = isEditableTarget(event.target) ? 178 : 188;
      setMenu({
        x: Math.max(8, Math.min(event.clientX, window.innerWidth - width - 8)),
        y: Math.max(8, Math.min(event.clientY, window.innerHeight - estimatedHeight - 8)),
        target,
        messageId: target?.closest('[data-message-id]')?.getAttribute('data-message-id') ?? null,
        sessionId: target?.closest('[data-session-id]')?.getAttribute('data-session-id') ?? null,
        hasSelection: selectedText(event.target).length > 0,
        editable: isEditableTarget(event.target),
        filePath: target?.closest('[data-file-path]')?.getAttribute('data-file-path') ?? null,
        detailSessionId: target?.closest('[data-detail-session]')?.getAttribute('data-detail-session') ?? null,
        detailKind: target?.closest('[data-detail-kind]')?.getAttribute('data-detail-kind') ?? null,
        detailResourceId: target?.closest('[data-detail-resource]')?.getAttribute('data-detail-resource') ?? null,
      });
    };

    const close = () => setMenu(null);
    window.addEventListener('contextmenu', open);
    window.addEventListener('click', close);
    window.addEventListener('blur', close);
    window.addEventListener('resize', close);
    window.addEventListener('keydown', close);
    return () => {
      window.removeEventListener('contextmenu', open);
      window.removeEventListener('click', close);
      window.removeEventListener('blur', close);
      window.removeEventListener('resize', close);
      window.removeEventListener('keydown', close);
    };
  }, []);

  const latestAssistantId = useMemo(() => {
    return [...messages].reverse().find((message) => message.role === 'assistant' && message.status !== 'pending')?.id;
  }, [messages]);

  const selectedSession = useMemo(
    () => sessions.find((session) => session.id === detailSessionId) || null,
    [detailSessionId, sessions],
  );
  const workingDirectorySession = useMemo(
    () => sessions.find((session) => session.id === workingDirectorySessionId) || null,
    [workingDirectorySessionId, sessions],
  );

  const updateSessionDirectory = async (path: string | null) => {
    if (!workingDirectorySessionId) return;
    try {
      const cleanPath = cleanWorkspacePath(path || '');
      await setSessionWorkingDirectory(workingDirectorySessionId, cleanPath || undefined);
      addToast({
        type: 'success',
        message: cleanPath
          ? t('gui.sessionDirectoryUpdated', { path: cleanPath })
          : t('gui.sessionUsesGlobalDirectoryShort'),
      });
      setWorkingDirectorySessionId(null);
    } catch (error) {
      addToast({ type: 'error', message: t('gui.sessionDirectoryUpdateFailed', { error: formatInvokeError(error) }) });
    }
  };

  if (!menu) {
    return (
      <>
        {selectedSession && (
          <SessionDetailDialog
            session={selectedSession}
            globalWorkingDirectory={config?.working_directory || ''}
            onClose={() => setDetailSessionId(null)}
            onEditWorkingDirectory={() => {
              setWorkingDirectorySessionId(selectedSession.id);
              setDetailSessionId(null);
            }}
          />
        )}
        {workingDirectorySession && (
          <WorkingDirectoryDialog
            title={t('gui.changeSessionDirectory')}
            description={t('gui.sessionDirectoryDescription')}
            initialPath={workingDirectorySession.working_directory || config?.working_directory || ''}
            allowEmpty
            emptyText={t('gui.useGlobalDirectory')}
            onConfirm={updateSessionDirectory}
            onCancel={() => setWorkingDirectorySessionId(null)}
          />
        )}
      </>
    );
  }

  const contextMessage = menu.messageId ? messages.find((message) => message.id === menu.messageId) : null;
  const contextSession = menu.sessionId ? sessions.find((session) => session.id === menu.sessionId) : null;
  const hasProcessText = contextMessage ? Boolean(serializeMessageProcessForCopy(contextMessage, config?.language)) : false;

  const editableItems: MenuItem[] = [
    {
      id: 'cut',
      label: t('context.cut'),
      icon: <Scissors className="h-4 w-4" />,
      action: () => cutFromContext(menu),
      disabled: !menu.editable || !menu.hasSelection,
    },
    {
      id: 'copy',
      label: t('context.copy'),
      icon: <Copy className="h-4 w-4" />,
      action: () => copyFromContext(menu, messages),
      disabled: !menu.hasSelection && !primaryMessageText(contextMessage),
    },
    {
      id: 'copy-thinking',
      label: t('gui.copyThinking'),
      icon: <Clock className="h-4 w-4" />,
      action: () => copyThinkingFromContext(menu, messages, config?.language),
      disabled: !menu.messageId || !hasProcessText,
    },
    {
      id: 'paste',
      label: t('context.paste'),
      icon: <TextCursorInput className="h-4 w-4" />,
      action: () => pasteIntoContext(menu),
      disabled: !menu.editable,
    },
    {
      id: 'select-all',
      label: t('context.selectAll'),
      icon: <Check className="h-4 w-4" />,
      action: () => selectAllFromContext(menu),
      disabled: !menu.editable && !menu.target?.closest('.codex-markdown'),
    },
  ];

  const sessionItems: MenuItem[] = contextSession ? [
    { id: 'session-fork', label: translateCurrent("ui.text.e13f6ee9b3ab"), icon: <FilePlus className="h-4 w-4" />, action: async () => {
      const fork = await invoke<Session>('fork_chat_session', { sessionId: contextSession.id });
      await useSessionStore.getState().refreshSessions();
      await usePanelStore.getState().openSession(fork.id);
    } },
    { id: 'session-copy-link', label: translateCurrent("ui.text.9af3467466c1"), icon: <Copy className="h-4 w-4" />, action: async () => {
      await writeClipboard(await invoke<string>('get_session_deep_link', { sessionId: contextSession.id }));
    } },
    ...(['copy', 'export'] as const).map((action): MenuItem => ({ id: `session-md-${action}`, label: action === 'copy' ? translateCurrent("ui.text.cd90cc3e94ff") : translateCurrent("ui.text.82b587d9bfba"), icon: <Copy className="h-4 w-4" />, action: async () => {
      const result = await invoke<{ content: string; filename: string; mime_type: string }>('export_current_session', { format: 'markdown', sessionId: contextSession.id });
      if (action === 'copy') { await writeClipboard(result.content); return; }
      const url = URL.createObjectURL(new Blob([result.content], { type: result.mime_type }));
      const anchor = document.createElement('a'); anchor.href = url; anchor.download = result.filename; anchor.click();
      setTimeout(() => URL.revokeObjectURL(url), 1000);
    } })),

    {
      id: 'session-detail',
      label: t('context.sessionDetail'),
      icon: <Info className="h-4 w-4" />,
      action: () => {
        setDetailSessionId(contextSession.id);
      },
    },
    {
      id: 'session-working-directory',
      label: t('context.changeWorkingDirectory'),
      icon: <FolderOpen className="h-4 w-4" />,
      action: () => {
        setWorkingDirectorySessionId(contextSession.id);
      },
    },
  ] : [];

  const appItems: MenuItem[] = [
    {
      id: 'new-session',
      label: t('context.newSession'),
      icon: <FilePlus className="h-4 w-4" />,
      action: async () => {
        await usePanelStore.getState().createSessionAndBindPanel();
      },
    },
    {
      id: 'toggle-sidebar',
      label: sidebarCollapsed ? t('context.expandSidebar') : t('context.collapseSidebar'),
      icon: sidebarCollapsed ? <PanelLeftOpen className="h-4 w-4" /> : <PanelLeftClose className="h-4 w-4" />,
      action: toggleSidebar,
    },
    {
      id: 'regenerate',
      label: t('context.regenerate'),
      icon: <RotateCcw className="h-4 w-4" />,
      action: async () => {
        if (latestAssistantId) {
          await regenerateMessage(latestAssistantId);
        }
      },
      disabled: !latestAssistantId,
    },
    {
      id: 'settings',
      label: t('context.settings'),
      icon: <Settings className="h-4 w-4" />,
      action: openSettings,
    },
  ];

  const detailItems: MenuItem[] = ['current', 'others', 'all'].map((action, index) => ({
    id: `detail-${action}`, label: [translateCurrent("ui.text.37ddd1196dda"), translateCurrent("ui.text.b92d86f4f557"), translateCurrent("ui.text.38cc84bcc9a9")][index], icon: <PanelLeftClose className="h-4 w-4" />,
    action: () => { window.dispatchEvent(new CustomEvent('poemai:detail-action', { detail: { sessionId: menu.detailSessionId, kind: menu.detailKind, resourceId: menu.detailResourceId, action } })); },
  }));
  const fileItems: MenuItem[] = (['vscode', 'reveal', 'copy'] as const).map((action, index) => ({
    id: `file-${action}`, label: [translateCurrent("ui.text.173c40f60c7b"), translateCurrent("ui.text.59eb1eedf334"), translateCurrent("ui.text.3e11925eb6cf")][index], icon: index === 2 ? <Copy className="h-4 w-4" /> : <FolderOpen className="h-4 w-4" />,
    action: () => changedFileAction(menu.filePath!, action),
  }));
  const items: MenuItem[] = menu.editable ? editableItems.filter(item => item.id !== 'copy-thinking')
    : menu.filePath ? [...fileItems, ...(menu.hasSelection ? editableItems.filter(item => item.id === 'copy') : [])]
     : menu.messageId ? [{ id: 'message-fork', label: translateCurrent("ui.text.34ac9e3cdbc0"), icon: <FilePlus className="h-4 w-4" />, action: async () => {
      const id = useSessionStore.getState().currentSession?.id;
      if (!id) throw new Error(translateCurrent("ui.text.bcdab8ef3335"));
      const fork = await invoke<Session>('fork_chat_session', { sessionId: id, messageId: menu.messageId });
      await useSessionStore.getState().refreshSessions(); await usePanelStore.getState().openSession(fork.id);
    } }, ...editableItems.filter(item => ['copy', 'copy-thinking', 'select-all'].includes(item.id)), ...(contextMessage?.role === 'assistant' ? [{ id: 'regenerate-current', label: t('context.regenerate'), icon: <RotateCcw className="h-4 w-4" />, action: () => regenerateMessage(contextMessage.id) }] : [])]
    : menu.detailSessionId ? detailItems
    : contextSession ? sessionItems
    : menu.hasSelection ? editableItems.filter(item => ['copy', 'select-all'].includes(item.id))
    : appItems;

  return (
    <>
      <div
        className="context-menu"
        style={{ left: menu.x, top: menu.y, maxHeight: `calc(100vh - ${menu.y + 8}px)`, overflowY: 'auto' }}
        onClick={(event) => event.stopPropagation()}
        role="menu"
      >
        {items.map((item, index) => (
          <button
            key={item.id}
            className={`context-menu-item ${
              index > 0 && item.id === 'new-session' && items.some((candidate) => candidate.id === 'cut' || candidate.id === 'session-detail')
                ? 'context-menu-separated'
                : ''
            }`}
            disabled={item.disabled}
            onClick={async () => {
              if (item.disabled) return;
              setMenu(null);
              try { await item.action(); }
              catch (error) { useUIStore.getState().addToast({ type: 'error', message: translateCurrent("ui.text.3b6a81833811", { p0: formatInvokeError(error) }) }); }
            }}
            role="menuitem"
            type="button"
          >
            {item.icon}
            <span>{item.label}</span>
          </button>
        ))}
      </div>
      {selectedSession && (
        <SessionDetailDialog
          session={selectedSession}
          globalWorkingDirectory={config?.working_directory || ''}
          onClose={() => setDetailSessionId(null)}
          onEditWorkingDirectory={() => {
            setWorkingDirectorySessionId(selectedSession.id);
            setDetailSessionId(null);
          }}
        />
      )}
      {workingDirectorySession && (
        <WorkingDirectoryDialog
          title={t('gui.changeSessionDirectory')}
          description={t('gui.sessionDirectoryDescription')}
          initialPath={workingDirectorySession.working_directory || config?.working_directory || ''}
          allowEmpty
          emptyText={t('gui.useGlobalDirectory')}
          onConfirm={updateSessionDirectory}
          onCancel={() => setWorkingDirectorySessionId(null)}
        />
      )}
    </>
  );
}

function primaryMessageText(message: ReturnType<typeof useMessageStore.getState>['messages'][number] | null | undefined) {
  return (message?.content || '').trim();
}

function SessionDetailDialog({
  session,
  globalWorkingDirectory,
  onClose,
  onEditWorkingDirectory,
}: {
  session: Session;
  globalWorkingDirectory: string;
  onClose: () => void;
  onEditWorkingDirectory: () => void;
}) {
  useLocaleRefresh();
  const { t } = useI18n();
  const effectiveDirectory = cleanWorkspacePath(session.working_directory || globalWorkingDirectory || '');
  const sessionCacheDir = effectiveDirectory
    ? `${effectiveDirectory.replace(/[\\/]+$/, '')}\\.poemai\\sessions\\${session.id}`
    : t('session.notSet');
  const transcriptPath = effectiveDirectory
    ? `${sessionCacheDir}\\transcript.poemai.txt`
    : t('session.notSet');

  const rows = [
    [t('session.title'), session.title],
    [t('session.sessionId'), session.id],
    [t('session.status'), session.status || '-'],
    [t('session.agent'), session.agent || '-'],
    [t('session.messageCount'), `${session.message_count}`],
    [t('session.createdAt'), formatDateTime(session.created_at)],
    [t('session.updatedAt'), formatDateTime(session.updated_at)],
    [t('session.workingDirectory'), session.working_directory || t('session.usingGlobalDirectory')],
    [t('session.effectiveDirectory'), effectiveDirectory || t('session.notSet')],
    [t('session.cacheDirectory'), sessionCacheDir],
    [t('session.transcript'), transcriptPath],
  ];

  return (
    <div
      className="fixed inset-0 flex items-center justify-center p-4 modal-overlay"
      style={{ zIndex: 9010 }}
      onClick={onClose}
    >
      <div
        className="modal-content modal-surface glass-dialog w-full max-w-2xl overflow-hidden"
        onClick={(event) => event.stopPropagation()}
      >
        <div className="flex items-center gap-3 border-b px-5 py-4" style={{ borderColor: 'var(--glass-border)' }}>
          <Info className="h-5 w-5" style={{ color: 'var(--color-accent)' }} />
          <div className="min-w-0 flex-1">
            <h3 className="truncate text-[15px] font-semibold" style={{ color: 'var(--color-text-primary)' }}>
              {t('session.detailTitle')}
            </h3>
            <p className="truncate text-[12px]" style={{ color: 'var(--color-text-secondary)' }}>
              {session.title}
            </p>
          </div>
          <button
            type="button"
            className="glass-button rounded-md px-3 py-1.5 text-[12px]"
            onClick={onEditWorkingDirectory}
            style={{ color: 'var(--color-accent)' }}
          >
            {t('session.changeWorkingDirectory')}
          </button>
        </div>

        <div className="max-h-[70vh] space-y-2 overflow-auto p-5">
          {rows.map(([label, value]) => (
            <div key={label} className="glass-inset grid grid-cols-[120px_minmax(0,1fr)] gap-3 rounded-md px-3 py-2 text-[12px]">
              <div style={{ color: 'var(--color-text-secondary)' }}>{label}</div>
              <div className="min-w-0 break-all font-mono" style={{ color: 'var(--color-text-primary)' }}>
                {value}
              </div>
            </div>
          ))}
        </div>

        <div className="flex justify-end border-t px-5 py-4" style={{ borderColor: 'var(--glass-border)' }}>
          <button type="button" className="glass-button rounded-md px-4 py-2 text-[13px]" onClick={onClose}>
            {t('common.close')}
          </button>
        </div>
      </div>
    </div>
  );
}

function formatDateTime(value: string) {
  const date = new Date(value);
  if (Number.isNaN(date.getTime())) return value || '-';
  return date.toLocaleString(currentLocale());
}
