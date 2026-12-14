import { currentLocale } from '../../i18n';
import { Message } from '../../stores/useMessageStore';
import { FileText, Wrench, Clock, Hash, Zap, ChevronDown, ChevronRight, ListChecks, RefreshCw } from 'lucide-react';
import { useEffect, useState } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { useSessionStore } from '../../stores/useSessionStore';
import { useI18n } from '../../i18n';
import { formatInvokeError } from '../../utils/errors';
import { formatToolValuePlain } from '../common/StructuredToolValue';

interface InspectorProps {
  message: Message | null;
  className?: string;
}

export function Inspector({ message, className = '' }: InspectorProps) {
  const [expandedSections, setExpandedSections] = useState<Set<string>>(new Set(['details', 'content']));
  const [tasks, setTasks] = useState<TaskInfo[]>([]);
  const [agents, setAgents] = useState<AgentStatus[]>([]);
  const [runtimeError, setRuntimeError] = useState<string | null>(null);
  const currentSessionId = useSessionStore((state) => state.currentSession?.id);
  const { t } = useI18n();

  const loadRuntimeOverview = async () => {
    setRuntimeError(null);
    try {
      const agentRequest = currentSessionId
        ? invoke<AgentStatus[]>('get_active_child_agents_for_session', { sessionId: currentSessionId })
        : Promise.resolve([]);
      const [taskList, agentList] = await Promise.all([
        invoke<TaskInfo[]>('list_tasks'),
        agentRequest,
      ]);
      setTasks(taskList);
      setAgents(agentList);
    } catch (error) {
      setRuntimeError(formatInvokeError(error));
    }
  };

  useEffect(() => {
    if (!message) {
      loadRuntimeOverview();
    }
  }, [message, currentSessionId]);

  const toggleSection = (section: string) => {
    const newExpanded = new Set(expandedSections);
    if (newExpanded.has(section)) {
      newExpanded.delete(section);
    } else {
      newExpanded.add(section);
    }
    setExpandedSections(newExpanded);
  };

  if (!message) {
    return (
      <div className={`p-4 overflow-y-auto ${className}`}>
        <div className="flex items-center justify-between mb-4">
          <h3 className="text-sm font-semibold" style={{ color: 'var(--color-text-primary)' }}>
            {t('inspector.runtimeStatus')}
          </h3>
          <button
            onClick={loadRuntimeOverview}
            className="p-1.5 rounded"
            style={{ color: 'var(--color-text-secondary)' }}
            title={t('common.refresh')}
          >
            <RefreshCw className="w-4 h-4" />
          </button>
        </div>

        <div className="space-y-4">
          {runtimeError && (
            <div className="text-xs p-3 rounded" style={{ backgroundColor: 'rgba(239, 68, 68, 0.1)', color: 'var(--color-danger)' }}>
              {runtimeError}
            </div>
          )}
          <div>
            <div className="flex items-center gap-2 mb-2 text-xs font-medium" style={{ color: 'var(--color-text-secondary)' }}>
              <ListChecks className="w-4 h-4" />
              {t('agents.planList')}
            </div>
            {tasks.length === 0 ? (
              <div className="text-xs p-3 rounded themed-card" style={{ color: 'var(--color-text-secondary)' }}>
                {t('agents.noPlans')}
              </div>
            ) : (
              <div className="space-y-2">
                {tasks.slice(0, 8).map((task) => (
                  <div key={task.id} className="p-3 rounded themed-card">
                    <div className="flex items-center justify-between gap-2">
                      <span className="text-sm truncate">{task.title}</span>
                      <span className="text-xs" style={{ color: 'var(--color-text-secondary)' }}>{task.status}</span>
                    </div>
                    <div className="mt-2 h-1 rounded overflow-hidden" style={{ backgroundColor: 'var(--color-bg-main)' }}>
                      <div className="h-full" style={{ width: `${Math.max(0, Math.min(100, task.progress))}%`, backgroundColor: 'var(--color-accent)' }} />
                    </div>
                    <div className="mt-1 text-xs truncate" style={{ color: 'var(--color-text-secondary)' }}>
                      {t('inspector.agentLabel', { value: task.assigned_agent || t('common.unassigned') })}
                    </div>
                  </div>
                ))}
              </div>
            )}
          </div>

          <div>
            <div className="flex items-center gap-2 mb-2 text-xs font-medium" style={{ color: 'var(--color-text-secondary)' }}>
              <Zap className="w-4 h-4" />
              {t('inspector.activeSessionAgents')}
            </div>
            {agents.length === 0 ? (
              <div className="text-xs p-3 rounded themed-card" style={{ color: 'var(--color-text-secondary)' }}>
                {t('inspector.noActiveSessionAgents')}
              </div>
            ) : (
              <div className="space-y-2">
                {agents.slice(0, 8).map((agent) => (
                  <div key={agent.id} className="p-3 rounded themed-card">
                    <div className="flex items-center justify-between gap-2">
                      <span className="text-sm truncate">{agent.name}</span>
                      <span className="text-xs" style={{ color: statusColor(agent.status) }}>{agent.status}</span>
                    </div>
                    {agent.current_task && (
                      <div className="mt-1 text-xs truncate" style={{ color: 'var(--color-text-secondary)' }}>
                        {agent.current_task}
                      </div>
                    )}
                  </div>
                ))}
              </div>
            )}
          </div>

          <div className="text-xs" style={{ color: 'var(--color-text-secondary)' }}>
            {t('inspector.runtimeHelp')}
          </div>
        </div>
      </div>
    );
  }

  const formatTime = (timestamp: number) => {
    return new Date(timestamp).toLocaleString(currentLocale(), {
      hour: '2-digit',
      minute: '2-digit',
      second: '2-digit',
    });
  };

  const Section = ({ id, title, icon, children }: { id: string; title: string; icon: React.ReactNode; children: React.ReactNode }) => (
    <div className="mb-3">
      <button
        onClick={() => toggleSection(id)}
        className="flex items-center gap-2 w-full text-left py-1"
      >
        {expandedSections.has(id) ? (
          <ChevronDown className="w-4 h-4" style={{ color: 'var(--color-text-secondary)' }} />
        ) : (
          <ChevronRight className="w-4 h-4" style={{ color: 'var(--color-text-secondary)' }} />
        )}
        {icon}
        <span className="text-sm font-medium" style={{ color: 'var(--color-text-primary)' }}>
          {title}
        </span>
      </button>
      {expandedSections.has(id) && (
        <div className="ml-6 mt-2">{children}</div>
      )}
    </div>
  );

  const toolUses = [
    ...(message.tool_uses || []),
    ...(message.tool_use ? [message.tool_use] : []),
  ];

  return (
    <div className={`p-4 overflow-y-auto ${className}`}>
      <div className="mb-4">
        <h3 className="text-sm font-semibold" style={{ color: 'var(--color-text-primary)' }}>
          {t('inspector.messageDetails')}
        </h3>
      </div>

      {/* 基本信息 */}
      <Section id="details" title={t('inspector.basicInfo')} icon={<FileText className="w-4 h-4" style={{ color: 'var(--color-accent)' }} />}>
        <div className="space-y-2 text-xs">
          <div className="flex items-center gap-2">
            <Hash className="w-3 h-3" style={{ color: 'var(--color-text-secondary)' }} />
            <span style={{ color: 'var(--color-text-secondary)' }}>ID:</span>
            <span style={{ color: 'var(--color-text-primary)' }} className="font-mono">
              {message.id.substring(0, 8)}...
            </span>
          </div>
          <div className="flex items-center gap-2">
            <Clock className="w-3 h-3" style={{ color: 'var(--color-text-secondary)' }} />
            <span style={{ color: 'var(--color-text-secondary)' }}>{t('inspector.time')}</span>
            <span style={{ color: 'var(--color-text-primary)' }}>
              {formatTime(message.timestamp)}
            </span>
          </div>
          <div className="flex items-center gap-2">
            <Zap className="w-3 h-3" style={{ color: 'var(--color-text-secondary)' }} />
            <span style={{ color: 'var(--color-text-secondary)' }}>{t('inspector.role')}</span>
            <span
              className="px-1.5 py-0.5 rounded"
              style={{
                backgroundColor: message.role === 'user' ? 'rgba(59, 130, 246, 0.1)' : 'rgba(16, 185, 129, 0.1)',
                color: message.role === 'user' ? 'var(--color-accent)' : 'var(--color-success)',
              }}
            >
              {message.role}
            </span>
          </div>
          <div className="flex items-center gap-2">
            <span style={{ color: 'var(--color-text-secondary)' }}>{t('inspector.status')}</span>
            <span
              className="px-1.5 py-0.5 rounded"
              style={{
                backgroundColor: message.status === 'complete' ? 'rgba(16, 185, 129, 0.1)' : 'rgba(245, 158, 11, 0.1)',
                color: message.status === 'complete' ? 'var(--color-success)' : 'var(--color-warning)',
              }}
            >
              {message.status}
            </span>
          </div>
        </div>
      </Section>

      {/* 内容 */}
      <Section id="content" title={t('inspector.content')} icon={<FileText className="w-4 h-4" style={{ color: 'var(--color-accent)' }} />}>
        <div
          className="p-2 rounded text-xs whitespace-pre-wrap max-h-48 overflow-y-auto"
          style={{
            backgroundColor: 'var(--color-bg-main)',
            color: 'var(--color-text-primary)',
          }}
        >
          {message.content || t('inspector.empty')}
        </div>
        <div className="mt-2 text-xs" style={{ color: 'var(--color-text-secondary)' }}>
          {t('inspector.characters', { count: message.content.length })}
        </div>
      </Section>

      {/* 工具调用 */}
      {toolUses.length > 0 && (
        <Section id="tool" title={t('inspector.toolCalls')} icon={<Wrench className="w-4 h-4" style={{ color: 'var(--color-accent)' }} />}>
          <div className="space-y-2">
            {toolUses.map((toolUse, index) => (
              <div
                key={`${toolUse.tool_use_id || toolUse.tool_name}-${index}`}
                className="p-2 rounded text-xs space-y-2"
                style={{ backgroundColor: 'var(--color-bg-main)' }}
              >
                <div>
                  <span style={{ color: 'var(--color-text-secondary)' }}>{t('inspector.tool')}</span>
                  <span className="ml-1 font-mono" style={{ color: 'var(--color-accent)' }}>
                    {toolUse.tool_name}
                  </span>
                </div>
                <div>
                  <span style={{ color: 'var(--color-text-secondary)' }}>{t('inspector.success')}</span>
                  <span
                    className="ml-1"
                    style={{ color: toolUse.success ? 'var(--color-success)' : 'var(--color-danger)' }}
                  >
                    {toolUse.success ? t('common.yes') : t('common.no')}
                  </span>
                </div>
                {toolUse.error && (
                  <div
                    className="p-2 rounded"
                    style={{ backgroundColor: 'rgba(239, 68, 68, 0.1)', color: 'var(--color-danger)' }}
                  >
                    {toolUse.error}
                  </div>
                )}
                {toolUse.result !== undefined && toolUse.result !== null && (
                  <div>
                    <div style={{ color: 'var(--color-text-secondary)' }} className="mb-1">{t('inspector.result')}</div>
                    <div
                      className="p-2 rounded overflow-x-auto text-xs font-mono"
                      style={{ backgroundColor: 'var(--color-bg-canvas)', color: 'var(--color-text-primary)' }}
                    >
                      {formatToolValuePlain(toolUse.result)}
                    </div>
                  </div>
                )}
              </div>
            ))}
          </div>
        </Section>
      )}

      {/* Token 估算 */}
      <Section id="tokens" title={t('inspector.tokenEstimate')} icon={<Hash className="w-4 h-4" style={{ color: 'var(--color-accent)' }} />}>
        <div className="grid grid-cols-2 gap-2 text-xs">
          <div className="p-2 rounded" style={{ backgroundColor: 'var(--color-bg-main)' }}>
            <div style={{ color: 'var(--color-text-secondary)' }}>{t('inspector.estimatedTokens')}</div>
            <div className="text-lg font-bold" style={{ color: 'var(--color-text-primary)' }}>
              ~{Math.ceil(message.content.length / 2)}
            </div>
          </div>
          <div className="p-2 rounded" style={{ backgroundColor: 'var(--color-bg-main)' }}>
            <div style={{ color: 'var(--color-text-secondary)' }}>{t('inspector.wordCount')}</div>
            <div className="text-lg font-bold" style={{ color: 'var(--color-text-primary)' }}>
              {message.content.split(/\s+/).filter(Boolean).length}
            </div>
          </div>
        </div>
      </Section>
    </div>
  );
}

interface TaskInfo {
  id: string;
  title: string;
  description: string;
  status: string;
  progress: number;
  assigned_agent: string;
  updated_at: string;
}

interface AgentStatus {
  id: string;
  name: string;
  status: string;
  current_task: string | null;
}

function statusColor(status: string): string {
  switch (status) {
    case 'running':
    case 'working':
      return 'var(--color-success)';
    case 'failed':
    case 'killed':
      return 'var(--color-danger)';
    default:
      return 'var(--color-text-secondary)';
  }
}
