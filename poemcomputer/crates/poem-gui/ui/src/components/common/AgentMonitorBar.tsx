import { currentLocale } from '../../i18n';
import { useCallback, useEffect, useState, useRef } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import { Users, ChevronDown, ChevronRight, Activity, Bot, X, Send, Square, ListChecks } from 'lucide-react';
import { useSessionStore } from '../../stores/useSessionStore';
import { useMessageStore } from '../../stores/useMessageStore';
import { useConfigStore } from '../../stores/useConfigStore';
import { useI18n, translate } from '../../i18n';
import { normalizeTodoStatus } from '../../utils/todos';

export const sidebarSectionButtonClass =
  'flex min-h-10 w-full items-center gap-2.5 rounded-md px-3 py-2.5 text-left text-[14px] font-medium leading-5 transition-colors hover:bg-black/5 active:bg-black/10 dark:hover:bg-white/5 dark:active:bg-white/10';
export const sidebarSectionIconClass = 'h-[18px] w-[18px] shrink-0';
export const sidebarSectionChevronClass = 'ml-auto h-4 w-4 shrink-0';
export const sidebarSectionCountClass = 'text-[12px] font-medium';

interface AgentProgress {
  tool_use_count: number;
  token_count: number;
  last_activity: string;
  recent_activities: string[];
}

interface AgentStatus {
  id: string;
  name: string;
  status: string;
  current_task: string | null;
  progress: AgentProgress | null;
  started_at: number | null;
  role?: string | null;
  output?: string | null;
  error?: string | null;
  unread_count?: number;
  pending_messages?: number;
  backgrounded?: boolean;
  session_id?: string | null;
}

/**
 * Agent 线程监控栏
 *
 * 只显示当前仍在运行的子 Agent。已结束、失败、停止的 Agent 不进入这里，
 * 避免把聊天记录、任务记录或历史 worker 误认为实时 Agent 列表。
 */
export function AgentMonitorBar() {
  const { t } = useI18n();
  const [workerSnapshot, setWorkers] = useState<AgentStatus[]>([]);
  const [expanded, setExpanded] = useState(false);
  const [selectedAgent, setSelectedAgent] = useState<AgentStatus | null>(null);
  const [followup, setFollowup] = useState('');
  const [busy, setBusy] = useState(false);
  const currentSessionId = useSessionStore((state) => state.currentSession?.id);
  const workers = workerSnapshot.filter(worker => worker.session_id === currentSessionId);

  const statusRequest = useRef(0);
  const selectedSession = useRef(currentSessionId);
  selectedSession.current = currentSessionId;
  const refreshStatus = useCallback(async () => {
    const request = ++statusRequest.current;
    if (!currentSessionId) {
      setWorkers([]);
      setSelectedAgent(null);
      return;
    }

    try {
      const activeWorkers = await invoke<AgentStatus[]>('get_active_child_agents_for_session', {
        sessionId: currentSessionId,
      });
      if (request !== statusRequest.current || selectedSession.current !== currentSessionId) return;
      setWorkers(activeWorkers);
      setSelectedAgent((current) => {
        if (!current) return null;
        return activeWorkers.find((worker) => worker.id === current.id) || null;
      });
    } catch (error) {
      console.error('Failed to fetch active agent status:', error);
    }
  }, [currentSessionId]);

  useEffect(() => {
    refreshStatus();
    const interval = setInterval(refreshStatus, 1500);
    const unlistenPromise = listen('agent-event', () => {
      refreshStatus();
    });
    return () => {
      ++statusRequest.current;
      clearInterval(interval);
      unlistenPromise.then((unlisten) => unlisten());
    };
  }, [refreshStatus]);

  const continueWorker = async (workerId: string) => {
    if (!followup.trim() || busy || !workers.some(worker => worker.id === workerId)) return;
    setBusy(true);
    try {
      await invoke('continue_agent_worker', { workerId, message: followup.trim(), parentSessionId: currentSessionId });
      setFollowup('');
      await refreshStatus();
    } catch (error) {
      console.error('Failed to continue agent worker:', error);
    } finally {
      setBusy(false);
    }
  };

  const stopWorker = async (workerId: string) => {
    if (busy || !workers.some(worker => worker.id === workerId)) return;
    setBusy(true);
    try {
      await invoke('stop_agent_worker', { workerId, parentSessionId: currentSessionId });
      await refreshStatus();
    } catch (error) {
      console.error('Failed to stop agent worker:', error);
    } finally {
      setBusy(false);
    }
  };

  const openAgentDetail = (worker: AgentStatus) => {
    setSelectedAgent(worker);
  };

  const activeCount = workers.length;
  const activeColor = activeCount > 0 ? 'var(--color-success)' : 'var(--color-text-secondary)';

  return (
    <div className="flex flex-col" style={{ color: 'var(--color-text-primary)' }}>
      <button
        onClick={() => setExpanded(!expanded)}
        className={sidebarSectionButtonClass}
        style={{ color: activeColor }}
      >
        <Users className={sidebarSectionIconClass} />
        <span className="min-w-0 flex-1">{t('agents.subAgents')}</span>
        <span className={sidebarSectionCountClass}>{activeCount}</span>
        {expanded ? <ChevronDown className={sidebarSectionChevronClass} /> : <ChevronRight className={sidebarSectionChevronClass} />}
      </button>

      {expanded && (
        <div
          className="flex flex-col gap-1.5 px-1.5 py-1"
          style={{ borderColor: 'var(--color-border)' }}
        >
          {workers.length === 0 ? (
            <div className="text-xs py-2" style={{ color: 'var(--color-text-secondary)' }}>
              {t('agents.noActive')}
            </div>
          ) : (
            workers.map((worker) => (
              <div key={worker.id} onClick={() => openAgentDetail(worker)} className="cursor-pointer">
                <AgentDetailCard worker={worker} />
              </div>
            ))
          )}
        </div>
      )}

      {selectedAgent && selectedAgent.session_id === currentSessionId && (
        <div
          className="fixed inset-0 flex items-center justify-center modal-overlay"
          style={{ zIndex: 9010 }}
          onClick={() => setSelectedAgent(null)}
        >
          <div
            className="modal-content modal-surface glass-dialog p-5 max-w-2xl w-full mx-4 overlay-scroll"
            onClick={(e) => e.stopPropagation()}
          >
            <div className="flex items-center justify-between mb-4">
              <h3 className="text-sm font-semibold" style={{ color: 'var(--color-text-primary)' }}>{selectedAgent.name}</h3>
              <button onClick={() => setSelectedAgent(null)} className="p-1 rounded transition-smooth hover:opacity-70">
                <X className="w-5 h-5" style={{ color: 'var(--color-text-secondary)' }} />
              </button>
            </div>
            <div className="space-y-3" style={{ color: 'var(--color-text-primary)' }}>
              <div className="flex items-center gap-2">
                <Bot className="w-4 h-4" style={{ color: 'var(--color-success)' }} />
                <span className="text-sm">{t('agents.status')}: {selectedAgent.status}</span>
              </div>
              <div className="grid grid-cols-2 gap-2 text-sm" style={{ color: 'var(--color-text-secondary)' }}>
                <div>{t('agents.role')}: {selectedAgent.role || '-'}</div>
                <div>{t('agents.background')}: {selectedAgent.backgrounded ? t('common.yes') : t('common.no')}</div>
                <div>{t('agents.unreadMessages')}: {selectedAgent.unread_count || 0}</div>
                <div>{t('agents.pendingMessages')}: {selectedAgent.pending_messages || 0}</div>
              </div>
              {selectedAgent.current_task && (
                <div className="text-sm" style={{ color: 'var(--color-text-secondary)' }}>
                  {t('agents.currentWork')}: {selectedAgent.current_task}
                </div>
              )}
              {selectedAgent.progress && (
                <div className="glass-inset grid grid-cols-2 gap-3 p-3 rounded-md">
                  <div className="text-sm">{t('agents.toolCalls')}: {selectedAgent.progress.tool_use_count}</div>
                  <div className="text-sm">{t('status.tokens')}: {selectedAgent.progress.token_count}</div>
                  <div className="text-sm">{t('agents.lastActivity')}: {selectedAgent.progress.last_activity}</div>
                  <div className="text-sm">{t('agents.started')}: {selectedAgent.started_at ? new Date(selectedAgent.started_at).toLocaleTimeString(currentLocale()) : '-'}</div>
                </div>
              )}
              {selectedAgent.progress?.recent_activities && selectedAgent.progress.recent_activities.length > 0 && (
                <div>
                  <div className="text-xs font-medium mb-2" style={{ color: 'var(--color-text-secondary)' }}>{t('agents.recentActivity')}</div>
                  <div className="max-h-48 overflow-y-auto space-y-1">
                    {selectedAgent.progress.recent_activities.map((a, i) => (
                      <div key={i} className="glass-inset text-xs p-2 rounded">
                        {a}
                      </div>
                    ))}
                  </div>
                </div>
              )}
              {selectedAgent.output && (
                <div>
                  <div className="text-xs font-medium mb-2" style={{ color: 'var(--color-text-secondary)' }}>{t('agents.outputSummary')}</div>
                  <pre className="glass-inset text-xs p-2 rounded max-h-40 overflow-auto whitespace-pre-wrap" style={{ color: 'var(--color-text-primary)' }}>
                    {selectedAgent.output}
                  </pre>
                </div>
              )}
              {selectedAgent.error && (
                <div className="text-xs p-2 rounded" style={{ backgroundColor: 'rgba(239, 68, 68, 0.1)', color: 'var(--color-danger)' }}>
                  {selectedAgent.error}
                </div>
              )}
              <div className="space-y-2 pt-2 border-t" style={{ borderColor: 'var(--color-border)' }}>
                <textarea
                  value={followup}
                  onChange={(e) => setFollowup(e.target.value)}
                  placeholder={t('agents.followupPlaceholder')}
                  rows={3}
                  className="w-full px-3 py-2 rounded-md text-sm outline-none resize-none"
                  style={{
                    backgroundColor: 'color-mix(in srgb, var(--color-bg-canvas) 42%, transparent)',
                    border: '1px solid var(--glass-border)',
                    color: 'var(--color-text-primary)',
                  }}
                />
                <div className="flex gap-2">
                  <button
                    onClick={() => continueWorker(selectedAgent.id)}
                    disabled={busy || !followup.trim()}
                    className="flex items-center justify-center gap-1 flex-1 px-3 py-2 rounded-md text-sm disabled:opacity-50"
                    style={{ backgroundColor: 'var(--color-accent)', color: 'white' }}
                  >
                    <Send className="w-4 h-4" />
                    {t('common.continue')}
                  </button>
                  <button
                    onClick={() => stopWorker(selectedAgent.id)}
                    disabled={busy || !['pending', 'running', 'working'].includes(selectedAgent.status)}
                    className="flex items-center justify-center gap-1 px-3 py-2 rounded-md text-sm disabled:opacity-50"
                    style={{ backgroundColor: 'rgba(239, 68, 68, 0.12)', color: 'var(--color-danger)' }}
                  >
                    <Square className="w-4 h-4" />
                    {t('common.stop')}
                  </button>
                </div>
              </div>
            </div>
          </div>
        </div>
      )}
    </div>
  );
}

export function CurrentTodoList({ expanded, onToggle }: { expanded: boolean; onToggle: () => void }) {
  const { t } = useI18n();
  const todos = useMessageStore((state) => state.currentTodos);
  const focusLatestTodoWrite = () => {
    const tools = Array.from(document.querySelectorAll<HTMLElement>('[data-tool-name]'))
      .filter((element) => {
        const name = element.dataset.toolName || '';
        return name.trim().toLowerCase().replace(/[\s_-]+/g, '') === 'todowrite';
      });
    const target = tools[tools.length - 1];
    if (!target) return;
    target.scrollIntoView({ behavior: 'smooth', block: 'center' });
    target.classList.add('search-highlight');
    window.setTimeout(() => target.classList.remove('search-highlight'), 2000);
  };

  if (todos.length === 0) {
    return null;
  }

  return (
    <div className="flex flex-col">
      <button
        type="button"
        onClick={onToggle}
        className={sidebarSectionButtonClass}
        style={{ color: 'var(--color-text-secondary)' }}
      >
        <ListChecks className={sidebarSectionIconClass} />
        <span className="min-w-0 flex-1">{t('agents.tasksHeader')}</span>
        <span className={sidebarSectionCountClass}>{todos.length}</span>
        {expanded ? <ChevronDown className={sidebarSectionChevronClass} /> : <ChevronRight className={sidebarSectionChevronClass} />}
      </button>
      {expanded && (
        <div className="space-y-1 px-1.5 py-1">
          {todos.map((todo, index) => (
            <button
              key={`${todo.content}-${index}`}
              type="button"
              onClick={focusLatestTodoWrite}
              className="todo-list-item w-full rounded-md px-2 py-1.5 text-left transition-fast"
              title={translate(useConfigStore.getState().config?.language, 'agent.locateTodoWrite')}
            >
              <div className="flex min-w-0 items-center gap-1.5">
                <span className="min-w-0 flex-1 truncate text-[12px] font-medium" style={{ color: 'var(--color-text-primary)' }}>
                  {todo.content}
                </span>
                <TodoStatusBadge status={todo.status} />
              </div>
              {todo.activeForm && (
                <div className="mt-0.5 truncate text-[11px]" style={{ color: 'var(--color-text-secondary)' }}>
                  {todo.activeForm}
                </div>
              )}
            </button>
          ))}
        </div>
      )}
    </div>
  );
}

function TodoStatusBadge({ status }: { status: string }) {
  const normalizedStatus = normalizeTodoStatus(status);
  const meta: Record<string, { label: string; color: string; background: string }> = {
    pending: {
      label: translate(useConfigStore.getState().config?.language, 'structured.status.pending'),
      color: 'var(--color-text-secondary)',
      background: 'var(--color-bg-main)',
    },
    in_progress: {
      label: translate(useConfigStore.getState().config?.language, 'structured.status.inProgress'),
      color: 'var(--color-accent)',
      background: 'rgba(59, 130, 246, 0.12)',
    },
    completed: {
      label: translate(useConfigStore.getState().config?.language, 'structured.status.completed'),
      color: 'var(--color-success)',
      background: 'rgba(24, 121, 78, 0.12)',
    },
  };
  const current = meta[normalizedStatus];

  return (
    <span
      className="shrink-0 rounded px-1.5 py-0.5 text-[10px] font-medium"
      style={{ color: current.color, backgroundColor: current.background }}
    >
      {current.label}
    </span>
  );
}

/**
 * 单个 Agent 详情卡片
 */
function AgentDetailCard({ worker }: { worker: AgentStatus }) {
  const statusColors: Record<string, string> = {
    pending: 'var(--color-warning)',
    running: 'var(--color-success)',
    working: 'var(--color-success)',
  };

  const statusColor = statusColors[worker.status] || 'var(--color-text-secondary)';

  const formatDuration = (startedAt: number | null) => {
    if (!startedAt) return '';
    const duration = Date.now() - startedAt;
    const seconds = Math.floor(duration / 1000);
    if (seconds < 60) return `${seconds}s`;
    const minutes = Math.floor(seconds / 60);
    const remainSeconds = seconds % 60;
    return `${minutes}m ${remainSeconds}s`;
  };

  return (
    <div
      className="flex flex-col gap-1 p-2 rounded-md border"
      style={{ backgroundColor: 'var(--color-bg-secondary)', borderColor: 'var(--color-border)' }}
    >
      <div className="flex items-center gap-2">
        <Bot className="w-3.5 h-3.5" style={{ color: statusColor }} />
        <span className="font-medium text-[12px]" style={{ color: 'var(--color-text-primary)' }}>
          {worker.name}
        </span>
        <span
          className="px-1.5 py-0.5 rounded-full text-[10px] font-medium"
          style={{ backgroundColor: `${statusColor}20`, color: statusColor }}
        >
          {worker.status}
        </span>
        {worker.started_at && (
          <span className="text-[10px] ml-auto" style={{ color: 'var(--color-text-secondary)' }}>
            {formatDuration(worker.started_at)}
          </span>
        )}
      </div>

      {worker.current_task && (
        <div className="text-[11px] truncate" style={{ color: 'var(--color-text-secondary)' }}>
          {translate(useConfigStore.getState().config?.language, 'agent.task')}: {worker.current_task}
        </div>
      )}

      {worker.progress && (
        <div className="flex items-center gap-3 text-[10px]" style={{ color: 'var(--color-text-secondary)' }}>
          <span>{translate(useConfigStore.getState().config?.language, 'agent.toolCalls')}: {worker.progress.tool_use_count}</span>
          <span>Tokens: {worker.progress.token_count}</span>
        </div>
      )}

      {worker.progress?.recent_activities && worker.progress.recent_activities.length > 0 && (
        <div className="flex flex-col gap-0.5 mt-1">
          <div className="flex items-center gap-1 text-[10px]" style={{ color: 'var(--color-text-secondary)' }}>
            <Activity className="w-2.5 h-2.5" />
            <span>{translate(useConfigStore.getState().config?.language, 'agent.recentActivity')}:</span>
          </div>
          {worker.progress.recent_activities.slice(0, 3).map((activity, i) => (
            <div key={i} className="text-[10px] truncate pl-4" style={{ color: 'var(--color-text-secondary)' }}>
              • {activity}
            </div>
          ))}
        </div>
      )}
    </div>
  );
}
