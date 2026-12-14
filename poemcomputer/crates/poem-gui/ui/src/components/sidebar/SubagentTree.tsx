import { formatInvokeError } from '../../utils/errors';
import { invoke } from '@tauri-apps/api/core';
import { Bot, ChevronDown, ChevronRight, CircleCheck, CircleX, LoaderCircle, Square } from 'lucide-react';
import { useCallback, useEffect, useState } from 'react';
import { MessageItem } from '../conversation/MessageItem';
import { subagentMessages, type AgentProtocolMessage } from '../../utils/subagentMessages';
import { useI18n } from '../../i18n';
import { canStopSubagent, isActiveSubagent } from '../../utils/subagentControls';

export interface ChildAgentStatus {
  id: string;
  name: string;
  status: string;
  current_task: string | null;
  output?: string | null;
  error?: string | null;
  role?: string | null;
  session_id?: string | null;
  backgrounded?: boolean;
}

interface SubagentTranscriptSnapshot { agentId: string; sessionId: string; messages: AgentProtocolMessage[]; events?: Record<string, unknown>[]; warnings?: string[] }

interface SubagentTreeProps {
  agents: ChildAgentStatus[];
  parentSessionId: string;
  onOpenAgent?: (agent: ChildAgentStatus, parentSessionId: string) => void;
}

export function SubagentTree({ agents, parentSessionId, onOpenAgent }: SubagentTreeProps) {
  if (agents.length === 0) return null;

  return (
    <div className="ml-5 mt-1 space-y-1 border-l pl-2" style={{ borderColor: 'color-mix(in srgb, var(--color-border) 76%, transparent)' }}>
      {agents.map((agent) => <SubagentNode key={`${parentSessionId}:${agent.id}`} agent={agent} parentSessionId={parentSessionId} onOpenAgent={onOpenAgent} />)}
    </div>
  );
}

function SubagentNode({ agent, parentSessionId, onOpenAgent }: { agent: ChildAgentStatus; parentSessionId: string; onOpenAgent?: (agent: ChildAgentStatus, parentSessionId: string) => void }) {
  const { t } = useI18n();
  const [expanded, setExpanded] = useState(false);
  const [snapshot, setSnapshot] = useState<SubagentTranscriptSnapshot | null>(null);
  const [loading, setLoading] = useState(false);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [stopping, setStopping] = useState(false);
  const [stopError, setStopError] = useState<string | null>(null);
  const terminalOutput = agent.error || agent.output || null;
  const isActive = isActiveSubagent(agent.status);

  const loadSnapshot = useCallback(async () => {
    setLoading(true);
    setLoadError(null);
    try {
      const result = await invoke<SubagentTranscriptSnapshot>('get_subagent_transcript', {
        agentId: agent.id,
        parentSessionId,
      });
      setSnapshot(result);
    } catch (error) {
      setLoadError(formatInvokeError(error));
    } finally {
      setLoading(false);
    }
  }, [agent.id, parentSessionId]);

  const stopAgent = async () => {
    if (stopping) return;
    setStopping(true);
    setStopError(null);
    try {
      await invoke('stop_agent_worker', { workerId: agent.id, parentSessionId });
    } catch (error) {
      setStopError(t('agents.stopFailed', { error: formatInvokeError(error) }));
    } finally {
      setStopping(false);
    }
  };

  useEffect(() => {
    if (!expanded) return;

    void loadSnapshot();
    if (!isActive) return;

    const interval = window.setInterval(() => void loadSnapshot(), 2000);
    return () => window.clearInterval(interval);
  }, [expanded, isActive, agent.status, agent.output, agent.error, loadSnapshot]);

  return (
    <div className="min-w-0">
      <div className="flex items-center gap-1">
        <button
          type="button"
          onClick={(event) => {
            event.preventDefault();
            event.stopPropagation();
            if (onOpenAgent) {
              onOpenAgent(agent, parentSessionId);
            } else {
              setExpanded((value) => !value);
            }
          }}
          aria-expanded={expanded}
          className="flex min-w-0 flex-1 items-center gap-1.5 rounded-md px-1.5 py-1.5 text-left transition-colors hover:bg-black/[0.045] dark:hover:bg-white/[0.055]"
          title={agent.current_task || agent.name}
        >
          {expanded ? <ChevronDown className="h-3.5 w-3.5 shrink-0" /> : <ChevronRight className="h-3.5 w-3.5 shrink-0" />}
          <StatusIcon status={agent.status} />
          <span className="min-w-0 flex-1 truncate text-[12px]" style={{ color: 'var(--color-text-primary)' }}>{agent.name}</span>
          <span className="shrink-0 text-[10px]" style={{ color: statusColor(agent.status) }}>{statusLabel(agent.status, t)}</span>
        </button>
        {canStopSubagent(agent.status) && (
          <button
            type="button"
            onClick={() => void stopAgent()}
            disabled={stopping}
            className="shrink-0 rounded p-1 disabled:opacity-40"
            style={{ color: 'var(--color-danger)' }}
            title={t('common.stop')}
            aria-label={t('common.stop')}
          >
            <Square className="h-3 w-3" />
          </button>
        )}
      </div>
      {stopError && <p role="alert" className="ml-7 break-words text-[10px]" style={{ color: 'var(--color-danger)' }}>{stopError}</p>}
      {agent.current_task && !expanded && (
        <div className="ml-7 truncate text-[10px]" style={{ color: 'var(--color-text-secondary)' }}>{agent.current_task}</div>
      )}
      {expanded && (
        <div className="ml-2 mt-1 max-h-80 overflow-y-auto rounded-md border p-2 text-[12px]" style={{ backgroundColor: 'color-mix(in srgb, var(--color-bg-secondary) 62%, transparent)', borderColor: 'var(--color-border)' }}>
          {loading && <div className="flex items-center gap-2 py-1" style={{ color: 'var(--color-text-secondary)' }}><LoaderCircle className="h-3.5 w-3.5 animate-spin" /> {t('subagentTree.loadingTranscript')}</div>}
          {loadError && <FallbackOutput content={terminalOutput} error={loadError} />}
          {!loading && !loadError && snapshot && <Transcript snapshot={snapshot} fallback={terminalOutput} sessionId={parentSessionId} />}
          {!loading && !loadError && !snapshot && <FallbackOutput content={terminalOutput} />}
        </div>
      )}
    </div>
  );
}

function StatusIcon({ status }: { status: string }) {
  if (status === 'completed') return <CircleCheck className="h-3.5 w-3.5 shrink-0" style={{ color: 'var(--color-success)' }} />;
  if (status === 'failed' || status === 'stopped') return <CircleX className="h-3.5 w-3.5 shrink-0" style={{ color: 'var(--color-danger)' }} />;
  return <Bot className="h-3.5 w-3.5 shrink-0" style={{ color: statusColor(status) }} />;
}

function statusColor(status: string) {
  if (status === 'completed') return 'var(--color-success)';
  if (status === 'failed' || status === 'stopped') return 'var(--color-danger)';
  if (status === 'pending' || status === 'interrupted') return 'var(--color-warning)';
  return 'var(--color-accent)';
}

function statusLabel(status: string, t: (key: string) => string) {
  const translated = new Set(['interrupted', 'completed', 'failed', 'pending', 'running', 'stopped', 'working', 'waiting_for_message', 'waiting']);
  if (translated.has(status)) {
    const key = status === 'waiting' ? 'waiting_for_message' : status;
    return t(`subagentTree.status.${key}`);
  }
  return status;
}

function Transcript({ snapshot, fallback, sessionId }: { snapshot: SubagentTranscriptSnapshot; fallback: string | null; sessionId:string }) {
  const messages = subagentMessages(snapshot.agentId, snapshot.events || [], snapshot.messages);
  if (!messages.length) return <FallbackOutput content={fallback} />;
  return <div className="space-y-3">{snapshot.warnings?.map((warning, index) => <p key={index} role="status">{warning}</p>)}{messages.map(message => <MessageItem key={message.id} message={message} readOnly sessionId={sessionId} />)}</div>;
}

function FallbackOutput({ content, error }: { content: string | null; error?: string | null }) {
  const { t } = useI18n();
  const text = content || error;
  return text ? <pre className="whitespace-pre-wrap break-words text-[12px] leading-5" style={{ color: error ? 'var(--color-danger)' : 'var(--color-text-primary)' }}>{text}</pre> : <div className="py-1 text-[11px]" style={{ color: 'var(--color-text-secondary)' }}>{t('subagentTree.noTranscript')}</div>;
}
