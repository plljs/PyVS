import { useShallow } from 'zustand/react/shallow';
import { translateCurrent, useI18n as useLocaleRefresh } from "../../i18n";
import { useState, useEffect, useMemo, useCallback, useRef } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import {
  MessageSquare,
  Plus,
  Trash2,
  PanelLeftClose,
  PanelLeft,
  Search,
  Keyboard,
  Download,
  FolderOpen,
  Info,
  ChevronDown,
  ChevronRight,
  TriangleAlert,
  Code2,
  Palette,
  FlaskConical,
} from 'lucide-react';
import { useSessionStore } from '../../stores/useSessionStore';
import { usePanelStore } from '../../stores/usePanelStore';
import { useConfigStore } from '../../stores/useConfigStore';
import { useUIStore } from '../../stores/useUIStore';
import { SearchResultsPanel } from '../common/SearchBar';
import { ConfirmDialog } from '../common/ConfirmDialog';
import { ShortcutHelp } from '../common/ShortcutHelp';
import { WorkingDirectoryDialog } from '../common/WorkingDirectoryDialog';
import { MobilePairDialog } from '../common/MobilePairDialog';
import { PluginSlot } from '../plugins/PluginSlot';
import { AccountBubble } from '../common/AccountBubble';
import {
  CurrentTodoList,
  sidebarSectionButtonClass,
  sidebarSectionChevronClass,
  sidebarSectionCountClass,
  sidebarSectionIconClass,
} from '../common/AgentMonitorBar';
import { ChildAgentStatus, SubagentTree } from './SubagentTree';
import { cleanWorkspacePath } from '../../utils/path';
import { sessionTimestamp } from '../../utils/sessionTime';
import { useI18n, translate } from '../../i18n';
import { Session } from '../../stores/useSessionStore';
import { formatInvokeError } from '../../utils/errors';
import { applyTheme } from '../../utils/theme';

interface SidebarProps {
  className?: string;
  activeProduct?: 'PoemCode' | 'PoemDesign' | 'PoemScience';
}

export function Sidebar({ className, activeProduct = 'PoemCode' }: SidebarProps) {
  useLocaleRefresh();
  const { sessions, currentSession, deleteSession, setSessionWorkingDirectory } = useSessionStore();
  const { config } = useConfigStore();
  const { sidebarCollapsed, toggleSidebar, openExportDialog, addToast, searchPanelOpen, setSearchPanelOpen, searchQuery, setSearchQuery, clearSearchResults } = useUIStore(useShallow((s) => ({ sidebarCollapsed: s.sidebarCollapsed, toggleSidebar: s.toggleSidebar, openExportDialog: s.openExportDialog, addToast: s.addToast, searchPanelOpen: s.searchPanelOpen, setSearchPanelOpen: s.setSearchPanelOpen, searchQuery: s.searchQuery, setSearchQuery: s.setSearchQuery, clearSearchResults: s.clearSearchResults })));
  const { t } = useI18n();

  const [showShortcuts, setShowShortcuts] = useState(false);
  const [showMobilePair, setShowMobilePair] = useState(false);
  const [deleteConfirm, setDeleteConfirm] = useState<string | null>(null);
  const [deletingSessionId, setDeletingSessionId] = useState<string | null>(null);
  const [sessionsExpanded, setSessionsExpanded] = useState(true);
  const [todosExpanded, setTodosExpanded] = useState(true);
  const [workingDirectoryDialog, setWorkingDirectoryDialog] = useState<null | 'new-session' | 'current-session'>(null);
  const [sessionGroupMode, setSessionGroupMode] = useState<'date' | 'workspace'>('date');
  const [workspaceSortMode, setWorkspaceSortMode] = useState<'time' | 'alpha'>('time');
  const [sessionFilter, setSessionFilter] = useState('');
  const [collapsedWorkspaces, setCollapsedWorkspaces] = useState<Record<string, boolean>>({});
  const [childAgentsBySession, setChildAgentsBySession] = useState<Record<string, ChildAgentStatus[]>>({});

  useEffect(() => {
    applyTheme(config?.theme);
  }, [config?.theme]);

  const childRequest = useRef(0);
  const refreshChildAgents = useCallback(async () => {
    const request = ++childRequest.current;
    try {
      const statuses = await invoke<ChildAgentStatus[]>('get_all_agent_status');
      const grouped: Record<string, ChildAgentStatus[]> = {};
      for (const status of statuses) {
        const sessionId = status.session_id;
        if (!sessionId || status.role === 'coordinator') continue;
        (grouped[sessionId] ||= []).push(status);
      }
      for (const agents of Object.values(grouped)) {
        agents.sort((left, right) => left.name.localeCompare(right.name, 'zh-Hans-CN'));
      }
      if (request === childRequest.current) setChildAgentsBySession(grouped);
    } catch (error) {
      console.error('Failed to fetch child agent tree:', error);
    }
  }, []);

  useEffect(() => {
    void refreshChildAgents();
    const interval = window.setInterval(() => {
      if (document.visibilityState === 'hidden') return;
      void refreshChildAgents();
    }, 4000);
    const unlistenPromise = listen('agent-event', () => void refreshChildAgents());
    return () => {
      ++childRequest.current;
      window.clearInterval(interval);
      void unlistenPromise.then((unlisten) => unlisten());
    };
  }, [refreshChildAgents]);

  const handleNewSession = async () => {
    setWorkingDirectoryDialog('new-session');
  };

  const createSessionWithWorkingDirectory = async (workingDirectory: string | null) => {
    try {
      // Phase 4 修复：统一初始标题，使用 Rust 默认 "新对话"（与 Ctrl+N 一致）
      const cleanSelected = cleanWorkspacePath(workingDirectory || '');
      await usePanelStore.getState().createSessionAndBindPanel(undefined, cleanSelected || undefined);
      addToast({ type: 'success', message: t('sidebar.sessionCreated') });
      setWorkingDirectoryDialog(null);
    } catch (error) {
      addToast({ type: 'error', message: t('sidebar.createSessionFailed') });
    }
  };

  const handleDeleteSession = async (sessionId: string) => {
    if (deletingSessionId) return;
    setDeletingSessionId(sessionId);
    try {
      await deleteSession(sessionId);
      addToast({ type: 'success', message: t('sidebar.sessionDeleted') });
      setDeleteConfirm(null);
    } catch (error) {
      addToast({ type: 'error', message: t('sidebar.deleteFailed') });
    } finally {
      setDeletingSessionId(null);
    }
  };

  const handleCurrentSessionWorkingDirectory = async () => {
    if (!currentSession) {
      addToast({ type: 'warning', message: t('gui.noCurrentSession') });
      return;
    }

    setWorkingDirectoryDialog('current-session');
  };

  const updateCurrentSessionWorkingDirectory = async (workingDirectory: string | null) => {
    if (!currentSession) return;
    try {
      const cleanPath = cleanWorkspacePath(workingDirectory || '');
      await setSessionWorkingDirectory(currentSession.id, cleanPath || undefined);
      addToast({
        type: 'success',
        message: cleanPath
          ? t('gui.sessionWorkingDirectorySet', { path: cleanPath })
          : t('gui.sessionUsesGlobalDirectory'),
      });
      setWorkingDirectoryDialog(null);
    } catch (error) {
      addToast({ type: 'error', message: t('gui.sessionWorkingDirectoryFailed', { error: formatInvokeError(error) }) });
    }
  };

  const currentWorkingDirectory = currentSession?.working_directory || config?.working_directory || '';
  const visibleSessions = useMemo(
    () => filterSessions(sessions, sessionFilter, config?.working_directory || ''),
    [sessions, sessionFilter, config?.working_directory],
  );
  const sessionGroups = useMemo(
    () => buildSessionGroups(visibleSessions, sessionGroupMode, workspaceSortMode, config?.working_directory || ''),
    [visibleSessions, sessionGroupMode, workspaceSortMode, config?.working_directory],
  );
  const searchActive = searchQuery.trim().length > 0;
  const toggleSearchPanel = () => {
    if (searchPanelOpen || searchActive) {
      setSearchPanelOpen(false);
      setSearchQuery('');
      clearSearchResults();
      return;
    }

    setSearchPanelOpen(true);
    window.setTimeout(() => {
      document.querySelector<HTMLInputElement>('[data-titlebar-search-input="true"]')?.focus();
    }, 0);
  };

  if (sidebarCollapsed) {
    return (
      <div className={`${className} flex flex-col items-center py-3 gap-2`} style={{ borderColor: 'var(--color-border)' }}>
        <button
          onClick={toggleSidebar}
          className="ui-icon-button"
          title={t('sidebar.expand')}
        >
          <PanelLeft className="w-5 h-5" />
        </button>

        <button
          onClick={handleNewSession}
          className="ui-icon-button"
          title={t('sidebar.newSession')}
        >
          <Plus className="w-5 h-5" />
        </button>

        <button
          onClick={() => {
            if (sidebarCollapsed) {
              toggleSidebar();
            }
            toggleSearchPanel();
          }}
          className="ui-icon-button"
          title={t('sidebar.search')}
        >
          <Search className="w-5 h-5" />
        </button>

        <div className="flex-1" />

        <button
          onClick={handleCurrentSessionWorkingDirectory}
          className="ui-icon-button"
          style={{ color: currentSession?.working_directory ? 'var(--color-accent)' : undefined }}
          title={currentWorkingDirectory ? t('gui.sessionWorkingDirectorySet', { path: currentWorkingDirectory }) : t('gui.noCurrentSession')}
        >
          <FolderOpen className="w-5 h-5" />
        </button>

        <AccountBubble collapsed onClick={() => setShowMobilePair(true)} />

        {showMobilePair && <MobilePairDialog onClose={() => setShowMobilePair(false)} />}
      </div>
    );
  }

  return (
    <>
      <div className={`${className} flex flex-col glass-panel rounded-2xl`}>
        {/* Header */}
        <div className="grid w-full grid-cols-6 gap-1 px-2 py-1.5">
            <button
              onClick={handleNewSession}
              className="ui-icon-button !h-8 !w-full"
              title={t('sidebar.newSession')}
            >
              <Plus className="w-4 h-4" />
            </button>
            <button
              onClick={toggleSearchPanel}
              className="ui-icon-button !h-8 !w-full"
              style={{ color: searchPanelOpen || searchQuery.trim() ? 'var(--color-accent)' : undefined }}
              title={t('search.placeholder')}
            >
              <Search className="w-4 h-4" />
            </button>
            <button
              onClick={toggleSidebar}
              className="ui-icon-button !h-8 !w-full"
              title={t('sidebar.collapse')}
            >
              <PanelLeftClose className="w-4 h-4" />
            </button>
            <button
              onClick={handleCurrentSessionWorkingDirectory}
              className="ui-icon-button !h-8 !w-full"
              style={{ color: currentSession?.working_directory ? 'var(--color-accent)' : undefined }}
              title={currentWorkingDirectory ? t('gui.sessionWorkingDirectorySet', { path: currentWorkingDirectory }) : t('gui.noCurrentSession')}
            >
              <FolderOpen className="w-4 h-4" />
            </button>
            <button
              onClick={() => setShowShortcuts(true)}
              className="ui-icon-button !h-8 !w-full"
              title={t('sidebar.shortcuts')}
            >
              <Keyboard className="w-4 h-4" />
            </button>
            <button
              onClick={openExportDialog}
              className="ui-icon-button !h-8 !w-full"
              title={t('sessionBundle.title')}
            >
              <Download className="w-4 h-4" />
            </button>
            <PluginSlot name="sidebar.toolbar" className="contents" />
        </div>

        {activeProduct !== 'PoemCode' ? (
          <div className="flex min-h-0 flex-1 flex-col items-center justify-center px-6 text-center product-placeholder">
            <div className="mb-3 rounded-2xl p-4 product-placeholder-icon">
              {(() => {
                const Icon = ({ PoemDesign: Palette, PoemScience: FlaskConical } as const)[activeProduct] || Code2;
                return <Icon className="h-8 w-8" />;
              })()}
            </div>
            <h3 className="text-sm font-semibold" style={{ color: 'var(--color-text-primary)' }}>{activeProduct}</h3>
            <p className="mt-1 text-xs" style={{ color: 'var(--color-text-secondary)' }}>{translateCurrent("ui.text.e2ced3befd55")}</p>
          </div>
        ) : (searchPanelOpen || searchActive) ? (
          <div className="min-h-0 flex-1">
            <SearchResultsPanel />
          </div>
        ) : (
          <>
            {/* Current task state remains global; child-agent history belongs below its parent session. */}
            <div className="space-y-1 px-2 pb-2 border-b pt-2" style={{ borderColor: 'color-mix(in srgb, var(--color-border) 70%, transparent)' }}>
              <CurrentTodoList
                expanded={todosExpanded}
                onToggle={() => setTodosExpanded((value) => !value)}
              />
            </div>

            {/* Sessions List */}
            <div className="flex-1 overflow-y-auto px-1.5 py-1.5">
          <button
            type="button"
            onClick={() => setSessionsExpanded((value) => !value)}
            className={sidebarSectionButtonClass}
            style={{ color: 'var(--color-text-secondary)' }}
          >
            <MessageSquare className={sidebarSectionIconClass} />
            <span className="min-w-0 flex-1">{t('sidebar.sessions')}</span>
            <span className={sidebarSectionCountClass}>{sessions.length}</span>
            {sessionsExpanded ? <ChevronDown className={sidebarSectionChevronClass} /> : <ChevronRight className={sidebarSectionChevronClass} />}
          </button>

          {sessionsExpanded && (
            <div className="space-y-1 px-1.5 py-1">
              <div className="space-y-1.5 px-1 py-1.5">
                <div className="ui-segmented">
                  {[
                    { id: 'date' as const, label: t('sidebar.groupByDate') },
                    { id: 'workspace' as const, label: t('sidebar.groupByWorkspace') },
                  ].map(option => (
                    <button
                      key={option.id}
                      type="button"
                      onClick={() => setSessionGroupMode(option.id)}
                      data-active={sessionGroupMode === option.id}
                    >
                      {option.label}
                    </button>
                  ))}
                </div>
                {sessionGroupMode === 'workspace' && (
                  <div className="ui-segmented">
                    {[
                      { id: 'time' as const, label: t('sidebar.workspaceSortTime') },
                      { id: 'alpha' as const, label: t('sidebar.workspaceSortAlpha') },
                    ].map(option => (
                      <button
                        key={option.id}
                        type="button"
                      onClick={() => setWorkspaceSortMode(option.id)}
                      data-active={workspaceSortMode === option.id}
                    >
                        {option.label}
                      </button>
                    ))}
                  </div>
                )}
                <div className="relative">
                  <Search className="pointer-events-none absolute left-2 top-1/2 h-3.5 w-3.5 -translate-y-1/2" style={{ color: 'var(--color-text-secondary)' }} />
                  <input
                    value={sessionFilter}
                    onChange={(event) => setSessionFilter(event.target.value)}
                    className="w-full rounded-lg py-2 pl-7 pr-2 text-[12px] outline-none"
                    placeholder={t('sidebar.sessionFilterPlaceholder')}
                    style={{
                      backgroundColor: 'var(--color-bg-input)',
                      color: 'var(--color-text-primary)',
                      boxShadow: 'inset 0 1px 3px rgba(0,0,0,0.18)',
                    }}
                  />
                </div>
              </div>

              {sessionGroups.map(group => {
                if (group.kind === 'date') {
                  return (
                    <div key={group.key} className="space-y-0.5">
                      <DateDivider label={group.label} count={group.sessions.length} />
                      {group.sessions.map(session => (
                        <SessionRow
                          key={session.id}
                          session={session}
                          currentSessionId={currentSession?.id}
                          globalWorkingDirectory={config?.working_directory || ''}
                          messageCountLabel={t('sidebar.messageCount', { count: session.message_count })}
                          deleting={deletingSessionId === session.id}
                          childAgents={childAgentsBySession[session.id] || []}
                          onSwitch={() => void usePanelStore.getState().openSession(session.id)}
                          onDelete={(event) => {
                            event.stopPropagation();
                            if (deletingSessionId) return;
                            setDeleteConfirm(session.id);
                          }}
                          deleteTitle={t('sidebar.deleteSession')}
                        />
                      ))}
                    </div>
                  );
                }

                const collapsed = collapsedWorkspaces[group.key] ?? false;
                return (
                  <div key={group.key} className="space-y-0.5">
                    <button
                      type="button"
                      onClick={() => setCollapsedWorkspaces(prev => ({ ...prev, [group.key]: !collapsed }))}
                      className="flex w-full items-center gap-1.5 rounded-md px-1.5 py-1.5 text-left transition-colors hover:bg-black/5 dark:hover:bg-white/5"
                      style={{ color: 'var(--color-text-secondary)' }}
                      title={group.workspace}
                    >
                      {collapsed ? <ChevronRight className="h-3.5 w-3.5 shrink-0" /> : <ChevronDown className="h-3.5 w-3.5 shrink-0" />}
                      <FolderOpen className="h-3.5 w-3.5 shrink-0" />
                      <span className="min-w-0 flex-1 truncate text-[11.5px]">{group.label}</span>
                      <span className="shrink-0 rounded px-1.5 py-0.5 text-[10px]" style={{ backgroundColor: 'var(--color-bg-secondary)' }}>
                        {group.sessions.length}
                      </span>
                    </button>
                    {!collapsed && workspaceSortMode === 'alpha' && (
                      <div className="space-y-0.5">
                        {group.sessions.map(session => (
                          <SessionRow
                            key={session.id}
                            session={session}
                            currentSessionId={currentSession?.id}
                            globalWorkingDirectory={config?.working_directory || ''}
                            messageCountLabel={t('sidebar.messageCount', { count: session.message_count })}
                            deleting={deletingSessionId === session.id}
                            childAgents={childAgentsBySession[session.id] || []}
                            onSwitch={() => void usePanelStore.getState().openSession(session.id)}
                            onDelete={(event) => {
                              event.stopPropagation();
                              if (deletingSessionId) return;
                              setDeleteConfirm(session.id);
                            }}
                            deleteTitle={t('sidebar.deleteSession')}
                          />
                        ))}
                      </div>
                    )}
                    {!collapsed && workspaceSortMode === 'time' && group.dateGroups.map(dateGroup => (
                      <div key={`${group.key}-${dateGroup.key}`} className="space-y-0.5">
                        <DateDivider label={dateGroup.label} count={dateGroup.sessions.length} compact />
                        {dateGroup.sessions.map(session => (
                          <SessionRow
                            key={session.id}
                            session={session}
                            currentSessionId={currentSession?.id}
                            globalWorkingDirectory={config?.working_directory || ''}
                            messageCountLabel={t('sidebar.messageCount', { count: session.message_count })}
                            deleting={deletingSessionId === session.id}
                            childAgents={childAgentsBySession[session.id] || []}
                            onSwitch={() => void usePanelStore.getState().openSession(session.id)}
                            onDelete={(event) => {
                              event.stopPropagation();
                              if (deletingSessionId) return;
                              setDeleteConfirm(session.id);
                            }}
                            deleteTitle={t('sidebar.deleteSession')}
                          />
                        ))}
                      </div>
                    ))}
                  </div>
                );
              })}

              {visibleSessions.length === 0 && (
                <div className="text-center py-8">
                  <MessageSquare className="w-8 h-8 mx-auto mb-2" style={{ color: 'var(--color-text-secondary)' }} />
                  <p className="text-sm" style={{ color: 'var(--color-text-secondary)' }}>
                    {sessions.length === 0 ? t('sidebar.noSessions') : t('sidebar.noMatchingSessions')}
                  </p>
                  <button
                    onClick={handleNewSession}
                    className="mt-2 text-sm px-3 py-1 rounded"
                    style={{ color: 'var(--color-accent)' }}
                  >
                    {t('sidebar.createFirstSession')}
                  </button>
                </div>
              )}
            </div>
          )}
            </div>

            <PluginSlot name="sidebar.footer" className="flex flex-col gap-1 px-3 py-2 border-t" style={{ borderColor: 'color-mix(in srgb, var(--color-border) 70%, transparent)' }} />

            {/* 账号气泡：固定在栏目下方，点击弹出账号详情 */}
            <div className="px-2 py-2 border-t" style={{ borderColor: 'color-mix(in srgb, var(--color-border) 70%, transparent)' }}>
              <AccountBubble onClick={() => setShowMobilePair(true)} />
            </div>
          </>
        )}

      </div>

      {showMobilePair && <MobilePairDialog onClose={() => setShowMobilePair(false)} />}

      {/* Delete Confirmation Dialog */}
      {deleteConfirm && (
        <ConfirmDialog
          title={t('sidebar.deleteSession')}
          message={t('sidebar.deleteSessionConfirm')}
          confirmText={t('common.delete')}
          danger
          loading={deletingSessionId === deleteConfirm}
          onConfirm={() => handleDeleteSession(deleteConfirm)}
          onCancel={() => setDeleteConfirm(null)}
        />
      )}

      {/* Shortcuts Help */}
      {showShortcuts && <ShortcutHelp onClose={() => setShowShortcuts(false)} />}

      {workingDirectoryDialog === 'new-session' && (
        <WorkingDirectoryDialog
          title={t('sidebar.newSessionWorkingDirectory')}
          description={t('sidebar.newSessionWorkingDirectoryDescription')}
          initialPath=""
          allowEmpty
          emptyText={t('sidebar.createWithGlobalDirectory')}
          onConfirm={createSessionWithWorkingDirectory}
          onCancel={() => setWorkingDirectoryDialog(null)}
        />
      )}

      {workingDirectoryDialog === 'current-session' && currentSession && (
        <WorkingDirectoryDialog
          title={t('sidebar.currentSessionDirectoryTitle')}
          description={t('sidebar.currentSessionDirectoryDesc')}
          initialPath={currentSession.working_directory || config?.working_directory || ''}
          allowEmpty
          emptyText={t('gui.useGlobalDirectory')}
          onConfirm={updateCurrentSessionWorkingDirectory}
          onCancel={() => setWorkingDirectoryDialog(null)}
        />
      )}
    </>
  );
}

interface DateGroup {
  key: string;
  label: string;
  sessions: Session[];
}

type SessionGroup =
  | DateGroup & { kind: 'date' }
  | {
      kind: 'workspace';
      key: string;
      label: string;
      workspace: string;
      sessions: Session[];
      dateGroups: DateGroup[];
    };

function SessionRow({
  session,
  currentSessionId,
  globalWorkingDirectory,
  messageCountLabel,
  deleting,
  childAgents,
  onSwitch,
  onDelete,
  deleteTitle,
}: {
  session: Session;
  currentSessionId?: string;
  globalWorkingDirectory: string;
  messageCountLabel: string;
  deleting: boolean;
  childAgents: ChildAgentStatus[];
  onSwitch: () => void;
  onDelete: (event: React.MouseEvent<HTMLButtonElement>) => void;
  deleteTitle: string;
}) {
  useLocaleRefresh();
  const workingDirectory = effectiveWorkspace(session, globalWorkingDirectory);
  const degraded = session.status === 'degraded';
  const isCurrent = currentSessionId === session.id;
  const hasChildAgents = childAgents.length > 0;
  const [childTreeExpanded, setChildTreeExpanded] = useState(false);
  const [detailsExpanded, setDetailsExpanded] = useState(false);
  const recoveryWarning = translate(
    useConfigStore.getState().config?.language,
    'sidebar.sessionRecoveryFailed',
  );

  useEffect(() => {
    if (!isCurrent) {
      setChildTreeExpanded(false);
    }
  }, [isCurrent]);

  const handleSessionClick = () => {
    if (degraded) return;
    if (!isCurrent) {
      onSwitch();
      if (hasChildAgents) setChildTreeExpanded(true);
      return;
    }
    if (hasChildAgents) {
      setChildTreeExpanded((expanded) => !expanded);
    }
  };

  return (
    <div>
      <div
        data-session-id={session.id}
        data-current={isCurrent ? 'true' : 'false'}
        onClick={handleSessionClick}
        aria-disabled={degraded}
        aria-expanded={hasChildAgents ? childTreeExpanded : undefined}
        className={`session-item group relative flex items-center gap-2 rounded-lg px-2.5 py-1.5 transition-all duration-150 glass-inset ${
          degraded ? 'cursor-not-allowed opacity-60' : 'cursor-pointer hover:opacity-95'
        }`}
        title={degraded ? `${session.title}\n${recoveryWarning}` : workingDirectory ? `${session.title}\n${workingDirectory}` : session.title}
        style={{
          background: isCurrent ? 'color-mix(in srgb, var(--color-text-primary) 8%, transparent)' : undefined,
          backdropFilter: 'blur(12px)',
          WebkitBackdropFilter: 'blur(12px)',
        }}
      >
        {hasChildAgents ? (
          <button type="button" className="shrink-0 rounded p-0.5" disabled={degraded}
            aria-label={`${session.title} · Agents`} aria-expanded={childTreeExpanded && isCurrent}
            onClick={event => { event.stopPropagation(); if (!isCurrent) onSwitch(); setChildTreeExpanded(value => !value); }}>
            {childTreeExpanded && isCurrent
              ? <ChevronDown className="h-3.5 w-3.5" style={{ color: 'var(--color-text-secondary)' }} />
              : <ChevronRight className="h-3.5 w-3.5" style={{ color: 'var(--color-text-secondary)' }} />}
          </button>
        ) : (
          <MessageSquare className="h-3.5 w-3.5 flex-shrink-0" style={{ color: isCurrent ? 'var(--color-text-primary)' : 'var(--color-text-secondary)' }} />
        )}
        <div className="min-w-0 flex-1">
          <div
            className="truncate text-[13px] leading-4"
            style={{
              color: isCurrent ? 'var(--color-text-primary)' : 'var(--color-text-primary)',
              fontWeight: isCurrent ? 600 : 500,
              letterSpacing: '0.01em',
            }}
          >
            {session.title}
          </div>
          <div className="session-meta flex items-center gap-2 text-[10.5px] leading-3 opacity-[0.62]" style={{ color: 'var(--color-text-secondary)' }}>
            <span>{formatSessionDate(sessionTimestamp(session))}</span>
            <span className="opacity-45">·</span>
            <span>{messageCountLabel}</span>
            {degraded && (
              <span className="inline-flex items-center gap-1 shrink-0" style={{ color: 'var(--color-danger)' }}>
                <TriangleAlert className="h-3 w-3" />
                {recoveryWarning}
              </span>
            )}
          </div>
        </div>
        <button
          type="button"
          onClick={(event) => {
            event.stopPropagation();
            setDetailsExpanded((expanded) => !expanded);
          }}
          className="session-detail-trigger rounded-md p-1 opacity-0 transition-opacity group-hover:opacity-100"
          style={{ color: detailsExpanded ? 'var(--color-accent)' : 'var(--color-text-secondary)' }}
          title={translateCurrent("ui.text.7076aac95034")}
          aria-label={translateCurrent("ui.text.7076aac95034")}
          aria-expanded={detailsExpanded}
        >
          <Info className="h-3.5 w-3.5" />
        </button>
        <button
          onClick={onDelete}
          disabled={deleting}
          className="rounded p-1 opacity-0 transition-opacity group-hover:opacity-100"
          style={{ color: 'var(--color-danger)' }}
          title={deleteTitle}
        >
          <Trash2 className="h-3.5 w-3.5" />
        </button>
      </div>
      {detailsExpanded && (
        <div className="session-detail-popover mx-2.5 mb-1.5 rounded-lg px-2.5 py-2 text-[11px]">
          <div className="session-detail-row">
            <span>{translateCurrent("ui.text.0a5f9a892960")}</span>
            <span>{formatSessionDate(sessionTimestamp(session))}</span>
          </div>
          <div className="session-detail-row">
            <span>{translateCurrent("ui.text.3db7b06b5f6d")}</span>
            <span className="truncate" title={workingDirectory}>{workingDirectory || translateCurrent("ui.text.2f5f1d6fbfb0")}</span>
          </div>
          {degraded && <div className="mt-1 text-[10px]" style={{ color: 'var(--color-danger)' }}>{recoveryWarning}</div>}
        </div>
      )}
      {isCurrent && childTreeExpanded && (
        <SubagentTree
          agents={childAgents}
          parentSessionId={session.id}
          onOpenAgent={(agent, parentSessionId) => {
            window.dispatchEvent(new CustomEvent('poemai:open-subagent', {
              detail: { agent, parentSessionId },
            }));
          }}
        />
      )}
    </div>
  );
}

function DateDivider({ label, count, compact = false }: { label: string; count: number; compact?: boolean }) {
  useLocaleRefresh();
  return (
    <div className={`flex items-center gap-2 ${compact ? 'px-2 py-0.5' : 'px-1 py-1.5'}`}>
      <div className="h-px flex-1" style={{ backgroundColor: 'var(--color-border)' }} />
      <span className={compact ? 'text-[10px]' : 'text-[11px] font-medium'} style={{ color: 'var(--color-text-secondary)' }}>
        {label}
      </span>
      <span className="rounded px-1.5 py-0.5 text-[10px]" style={{ backgroundColor: 'var(--color-bg-secondary)', color: 'var(--color-text-secondary)' }}>
        {count}
      </span>
      <div className="h-px flex-1" style={{ backgroundColor: 'var(--color-border)' }} />
    </div>
  );
}

function filterSessions(sessions: Session[], query: string, globalWorkingDirectory: string) {
  const normalized = query.trim().toLowerCase();
  if (!normalized) return sessions;

  return sessions.filter(session => {
    const workspace = effectiveWorkspace(session, globalWorkingDirectory);
    const date = formatSessionDate(sessionTimestamp(session));
    const dateKey = sessionDateKey(sessionTimestamp(session));
    const haystack = [
      session.id,
      session.title,
      session.status,
      session.agent || '',
      workspace,
      date,
      dateKey,
      workspaceName(workspace),
      `${session.message_count}`,
    ].join('\n').toLowerCase();
    return haystack.includes(normalized);
  });
}

function buildSessionGroups(
  sessions: Session[],
  mode: 'date' | 'workspace',
  workspaceSortMode: 'time' | 'alpha',
  globalWorkingDirectory: string,
): SessionGroup[] {
  if (mode === 'date') {
    return groupByDate(sortByTime(sessions)).map(group => ({ ...group, kind: 'date' as const }));
  }

  const workspaceMap = new Map<string, Session[]>();
  for (const session of sessions) {
    const workspace = effectiveWorkspace(session, globalWorkingDirectory) || translate(useConfigStore.getState().config?.language, 'sidebar.noWorkingDirectory');
    const key = normalizeWorkspaceKey(workspace);
    workspaceMap.set(key, [...(workspaceMap.get(key) || []), session]);
  }

  return [...workspaceMap.entries()]
    .map(([key, items]) => {
      const workspace = effectiveWorkspace(items[0], globalWorkingDirectory) || translate(useConfigStore.getState().config?.language, 'sidebar.noWorkingDirectory');
      const sortedItems = workspaceSortMode === 'alpha'
        ? [...items].sort((a, b) => a.title.localeCompare(b.title, 'zh-Hans-CN'))
        : sortByTime(items);
      return {
        kind: 'workspace' as const,
        key,
        label: workspaceName(workspace),
        workspace,
        sessions: sortedItems,
        dateGroups: groupByDate(sortedItems),
      };
    })
    .sort((a, b) => {
      if (workspaceSortMode === 'alpha') return a.label.localeCompare(b.label, 'zh-Hans-CN');
      const aTime = Math.max(...a.sessions.map(sessionTime));
      const bTime = Math.max(...b.sessions.map(sessionTime));
      return bTime - aTime;
    });
}

function groupByDate(sessions: Session[]): DateGroup[] {
  const map = new Map<string, Session[]>();
  for (const session of sessions) {
    const key = sessionDateKey(sessionTimestamp(session));
    map.set(key, [...(map.get(key) || []), session]);
  }
  return [...map.entries()]
    .sort(([a], [b]) => b.localeCompare(a))
    .map(([key, items]) => ({
      key,
      label: dateGroupLabel(key),
      sessions: sortByTime(items),
    }));
}

function sortByTime(sessions: Session[]) {
  return [...sessions].sort((a, b) => sessionTime(b) - sessionTime(a));
}

function sessionTime(session: Session) {
  return new Date(sessionTimestamp(session)).getTime() || 0;
}

function sessionDateKey(value: string) {
  const date = new Date(value);
  if (!(date.getTime() > 0)) return translate(useConfigStore.getState().config?.language, 'sidebar.unknownDate');
  const year = date.getFullYear();
  const month = `${date.getMonth() + 1}`.padStart(2, '0');
  const day = `${date.getDate()}`.padStart(2, '0');
  return `${year}-${month}-${day}`;
}

function formatSessionDate(value: string) {
  const date = new Date(value);
  if (!(date.getTime() > 0)) return translate(useConfigStore.getState().config?.language, 'sidebar.unknownDate');
  const now = new Date();
  const diffDays = Math.floor((now.getTime() - date.getTime()) / (1000 * 60 * 60 * 24));
  const h = `${date.getHours()}`.padStart(2, '0');
  const m = `${date.getMinutes()}`.padStart(2, '0');
  if (diffDays === 0) return `${h}:${m}`;
  if (diffDays === 1) return translateCurrent("ui.text.67ca566973e3", { p0: h, p1: m });
  if (diffDays < 7) {
    const wd = [translateCurrent("ui.text.ee239f394329"), translateCurrent("ui.text.c430f4c12eaa"), translateCurrent("ui.text.d1378a68e620"), translateCurrent("ui.text.2961168962be"), translateCurrent("ui.text.e9d3b01a5a00"), translateCurrent("ui.text.572388f3b096"), translateCurrent("ui.text.f9aa11dbb15c")][date.getDay()];
    return `${wd} ${h}:${m}`;
  }
  const month = `${date.getMonth() + 1}`.padStart(2, '0');
  const day = `${date.getDate()}`.padStart(2, '0');
  return `${month}-${day} ${h}:${m}`;
}

function dateGroupLabel(key: string) {
  const unknownLabel = translate(useConfigStore.getState().config?.language, 'sidebar.unknownDate');
  if (key === unknownLabel) return key;
  const today = sessionDateKey(new Date().toISOString());
  const yesterday = new Date();
  yesterday.setDate(yesterday.getDate() - 1);
  const yesterdayKey = sessionDateKey(yesterday.toISOString());
  if (key === today) return translate(useConfigStore.getState().config?.language, 'sidebar.today');
  if (key === yesterdayKey) return translate(useConfigStore.getState().config?.language, 'sidebar.yesterday');
  return key;
}

function effectiveWorkspace(session: Session, globalWorkingDirectory: string) {
  return cleanWorkspacePath(session.working_directory || globalWorkingDirectory || '');
}

function workspaceName(path: string) {
  const trimmed = path.trim();
  if (!trimmed) return translate(useConfigStore.getState().config?.language, 'sidebar.noWorkingDirectory');
  const normalized = trimmed.replace(/[\\/]+$/, '');
  const parts = normalized.split(/[\\/]/).filter(Boolean);
  return parts[parts.length - 1] || normalized;
}

function normalizeWorkspaceKey(path: string) {
  return cleanWorkspacePath(path).toLowerCase().replace(/[\\/]+$/, '') || 'unset';
}
