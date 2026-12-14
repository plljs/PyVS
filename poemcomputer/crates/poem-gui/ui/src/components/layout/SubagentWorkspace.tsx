import { formatInvokeError, isQueryCancellation } from '../../utils/errors';
import { translateCurrent, useI18n as useLocaleRefresh } from "../../i18n";
import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { Bot, CircleCheck, CircleX, LoaderCircle, Pause, Square, X } from 'lucide-react';
import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import type { ChildAgentStatus } from '../sidebar/SubagentTree';
import { SubagentComposer, type SubagentApiChoice } from '../input/SubagentComposer';
import { MessageItem } from '../conversation/MessageItem';
import { subagentMessages, type AgentProtocolMessage } from '../../utils/subagentMessages';
import { usePermissionStore } from '../../stores/usePermissionStore';
import { SUBAGENT_MESSAGE_MAX_BYTES, canInterruptSubagent, canMessageSubagent, canResumeSubagent, canStopSubagent, isActiveSubagent } from '../../utils/subagentControls';

interface Snapshot { messages: AgentProtocolMessage[]; events?: Record<string, unknown>[]; warnings?: string[]; model?: string | null; profileId?: string | null; provider?: string | null; providerName?: string | null }

interface Props {
  parentSessionId: string;
  initialAgent: ChildAgentStatus;
  openRevision?: number;
  onClose: () => void;
}

export function SubagentWorkspace({ parentSessionId, initialAgent, openRevision, onClose }: Props) {
  useLocaleRefresh();
  const [agents, setAgents] = useState<ChildAgentStatus[]>([initialAgent]);
  const [selectedId, setSelectedId] = useState(initialAgent.id);
  const [snapshots, setSnapshots] = useState<Record<string, Snapshot>>({});
  const [loadErrors, setLoadErrors] = useState<Record<string, string>>({});
  const [sendErrors, setSendErrors] = useState<Record<string, string>>({});
  const [listError, setListError] = useState('');
  const snapshotRequests = useRef<Record<string, number>>({});
  const pendingSnapshots = useRef(new Set<string>());
  const dirtySnapshots = useRef(new Set<string>());
  const currentParent = useRef(parentSessionId);
  currentParent.current = parentSessionId;
  const [apiByAgent, setApiByAgent] = useState<Record<string, SubagentApiChoice>>({});
  const [drafts, setDrafts] = useState<Record<string, string>>({});
  const draftRevisions = useRef<Record<string, number>>({});
  const [pendingSends, setPendingSends] = useState<Record<string, boolean>>({});
  const [pendingStops, setPendingStops] = useState<Record<string, boolean>>({});
  const [pendingControls, setPendingControls] = useState<Record<string, boolean>>({});
  const operationInFlight = useRef(new Set<string>());
  // 只读订阅权限队列 requests；子 agent 的权限请求 sessionId 为父会话 id，按它过滤。
  const permissionRequests = usePermissionStore(state => state.requests);
  const pendingPermissionCount = useMemo(
    () => permissionRequests.filter(request => request.sessionId === parentSessionId).length,
    [permissionRequests, parentSessionId],
  );
  useEffect(() => { setAgents([initialAgent]); setSelectedId(initialAgent.id); setSnapshots({}); setLoadErrors({}); setApiByAgent({}); }, [parentSessionId]);
  useEffect(() => { setSelectedId(initialAgent.id); }, [initialAgent.id, openRevision]);
  const selected = agents.find((agent) => agent.id === selectedId) || initialAgent;
  const draft = drafts[selected.id] || '';
  const sending = pendingSends[selected.id] || false;
  const stopping = pendingStops[selected.id] || false;
  const controlling = pendingControls[selected.id] || false;
  const operationPending = sending || stopping || controlling;
  const sendError = sendErrors[selected.id] || '';
  const cancelledError = isQueryCancellation(selected.error);
  const setDraft = (value: string) => { const id = selected.id; draftRevisions.current[id] = (draftRevisions.current[id] || 0) + 1; setDrafts(current => ({ ...current, [id]: value })); };
  const setSending = (value: boolean) => { const id = selected.id; setPendingSends(current => ({ ...current, [id]: value })); };
  const setSendError = (value: string) => { const id = selected.id; setSendErrors(current => ({ ...current, [id]: value })); };


  const listRequest = useRef(0);
  const refresh = useCallback(async () => {
    const request = ++listRequest.current;
    try {
      const result = await invoke<ChildAgentStatus[]>('list_child_agents_for_session', { sessionId: parentSessionId });
      if (currentParent.current !== parentSessionId || request !== listRequest.current) return;
      setAgents(result.some(agent => agent.id === initialAgent.id) ? result : [initialAgent, ...result]);
      setListError('');
    } catch (error) {
      if (currentParent.current === parentSessionId && request === listRequest.current) {
        setAgents((current) => current.length ? current : [initialAgent]);
        setListError(formatInvokeError(error));
      }
    }
  }, [initialAgent, parentSessionId]);

  const loadSnapshot = useCallback(async (agentId: string) => {
    const pendingKey = `${parentSessionId}:${agentId}`;
    // 已有在途请求：不丢弃，只记脏标记，在途请求结束前由下面的循环补拉一次
    if (pendingSnapshots.current.has(pendingKey)) { dirtySnapshots.current.add(pendingKey); return; }
    pendingSnapshots.current.add(pendingKey);
    try {
      do {
        // 发请求前清除脏标记；请求期间到达的事件会重新置位，从而触发下一轮
        dirtySnapshots.current.delete(pendingKey);
        const request = (snapshotRequests.current[agentId] || 0) + 1;
        snapshotRequests.current[agentId] = request;
        try {
          const snapshot = await invoke<Snapshot>('get_subagent_transcript', { agentId, parentSessionId });
          if (currentParent.current !== parentSessionId || snapshotRequests.current[agentId] !== request) return;
          setSnapshots((current) => ({ ...current, [agentId]: snapshot }));
          setLoadErrors(current => ({ ...current, [agentId]: '' }));
        } catch (error) {
          if (currentParent.current === parentSessionId && snapshotRequests.current[agentId] === request) setLoadErrors(current => ({ ...current, [agentId]: formatInvokeError(error) }));
        }
      } while (dirtySnapshots.current.has(pendingKey));
    } finally {
      pendingSnapshots.current.delete(pendingKey);
      dirtySnapshots.current.delete(pendingKey);
    }
  }, [parentSessionId]);

  useEffect(() => {
    void refresh();
    const timer = window.setInterval(() => void refresh(), 2000);
    return () => { ++listRequest.current; window.clearInterval(timer); };
  }, [refresh]);

  useEffect(() => { void loadSnapshot(selected.id); }, [loadSnapshot, selected.id, selected.status, selected.output, selected.error]);

  useEffect(() => {
    let disposed = false;
    let unsubscribe: (() => void) | undefined;
    let refreshTimer: number | undefined;
    const setup = async () => {
      const unlisten = await listen<{ agentId: string; parentSessionId?: string; event: Record<string, unknown> }>('subagent-query-event', (event) => {
        if (disposed || !event.payload?.agentId) return;
        if ((event.payload.parentSessionId && event.payload.parentSessionId !== parentSessionId) || event.payload.agentId !== selected.id || refreshTimer !== undefined) return;
        refreshTimer = window.setTimeout(() => { refreshTimer = undefined; if (!disposed) void loadSnapshot(selected.id); }, 150);
      });
      if (disposed) unlisten(); else unsubscribe = unlisten;
    };
    void setup().catch(error => console.warn('subagent-query-event listen failed', formatInvokeError(error)));
    return () => { disposed = true; unsubscribe?.(); if (refreshTimer !== undefined) window.clearTimeout(refreshTimer); };
  }, [selected.id, loadSnapshot]);

  useEffect(() => {
    if (!selected.id || !isActiveSubagent(selected.status)) return;
    const interval = window.setInterval(() => void loadSnapshot(selected.id), 700);
    return () => window.clearInterval(interval);
  }, [loadSnapshot, selected.id, selected.status]);

  const sendFollowup = async () => {
    const message = draft.trim();
    const agentId = selected.id;
    const draftRevision = draftRevisions.current[agentId] || 0;
    if (!message || operationInFlight.current.has(agentId) || !canMessageSubagent(selected.status)) return;
    if (new TextEncoder().encode(message).length > SUBAGENT_MESSAGE_MAX_BYTES) {
      setSendError(translateCurrent('subagentTree.messageTooLong'));
      return;
    }
    operationInFlight.current.add(agentId);
    setSending(true);
    setSendError('');
    try {
      const choice = apiByAgent[agentId];
      await invoke('continue_agent_worker', { workerId: agentId, message, parentSessionId, apiModel: choice?.model || undefined, apiProfileId: choice?.profileId });
      setDrafts(current => (draftRevisions.current[agentId] || 0) === draftRevision ? { ...current, [agentId]: '' } : current);
      await refresh();
      await loadSnapshot(selected.id);
    } catch (error) {
      setSendError(formatInvokeError(error));
    } finally {
      operationInFlight.current.delete(agentId);
      setSending(false);
    }
  };

  const stopAgent = async () => {
    const agentId = selected.id;
    if (operationInFlight.current.has(agentId) || !canStopSubagent(selected.status)) return;
    operationInFlight.current.add(agentId);
    setPendingStops(current => ({ ...current, [agentId]: true }));
    setSendErrors(current => ({ ...current, [agentId]: '' }));
    try {
      await invoke('stop_agent_worker', { workerId: agentId, parentSessionId });
      await refresh();
      await loadSnapshot(agentId);
    } catch (error) {
      setSendErrors(current => ({ ...current, [agentId]: translateCurrent('agents.stopFailed', { error: formatInvokeError(error) }) }));
    } finally {
      operationInFlight.current.delete(agentId);
      setPendingStops(current => ({ ...current, [agentId]: false }));
    }
  };

  const controlAgent = async (operation: 'interrupt' | 'resume') => {
    const agentId = selected.id;
    if (operationInFlight.current.has(agentId)) return;
    if (operation === 'interrupt' ? !canInterruptSubagent(selected.status, selected.backgrounded) : !canResumeSubagent(selected.status)) return;
    operationInFlight.current.add(agentId);
    setPendingControls(current => ({ ...current, [agentId]: true }));
    setSendErrors(current => ({ ...current, [agentId]: '' }));
    try {
      await invoke(operation === 'interrupt' ? 'interrupt_agent_worker' : 'resume_agent_worker', { workerId: agentId, parentSessionId });
      await refresh();
      await loadSnapshot(agentId);
    } catch (error) {
      setSendErrors(current => ({ ...current, [agentId]: formatInvokeError(error) }));
    } finally {
      operationInFlight.current.delete(agentId);
      setPendingControls(current => ({ ...current, [agentId]: false }));
    }
  };

  const statusIcon = useMemo(() => {
    if (selected.status === 'completed') return <CircleCheck className="h-3.5 w-3.5" style={{ color: 'var(--color-success)' }} />;
    if (selected.status === 'failed' || selected.status === 'stopped') return <CircleX className="h-3.5 w-3.5" style={{ color: 'var(--color-danger)' }} />;
    return <Bot className="h-3.5 w-3.5" style={{ color: 'var(--color-accent)' }} />;
  }, [selected.status]);
  const snapshot = snapshots[selected.id];
  const messages = useMemo(() => subagentMessages(selected.id, snapshot?.events || [], snapshot?.messages || []), [selected.id, snapshot]);
  const canSend = canMessageSubagent(selected.status);
  const canResume = canResumeSubagent(selected.status);
  const canStop = canStopSubagent(selected.status);
  const canInterrupt = canInterruptSubagent(selected.status, selected.backgrounded);
  const budgetNote = useMemo(() => parseBudgetNote(selected.output), [selected.output]);


  return (
    <aside className="subagent-workspace flex min-h-0 min-w-0 flex-1 flex-col" style={{ borderLeft: '1px solid color-mix(in srgb, var(--color-border) 55%, transparent)' }}>
      <div className="flex h-11 shrink-0 items-center overflow-x-auto px-1.5 pt-1.5 glass-panel" style={{ backgroundColor: 'color-mix(in srgb, var(--glass-bg) 70%, transparent)', backdropFilter: 'var(--glass-blur)' }}>
        {/* 只显示被点击打开的那一个子 Agent，不把该会话的所有子 Agent 一次性铺成标签。 */}
        {[selected].map((agent) => (
          <button key={agent.id} type="button" onClick={() => setSelectedId(agent.id)} className={`subagent-tab flex h-8 max-w-[190px] shrink-0 items-center gap-1.5 rounded-t-lg px-3 text-xs${agent.id === selected.id ? ' subagent-tab-active' : ''}`} style={{ color: agent.id === selected.id ? 'var(--color-text-primary)' : 'var(--color-text-secondary)', backgroundColor: agent.id === selected.id ? 'var(--color-bg-secondary)' : 'transparent' }} title={agent.current_task || agent.name}>
            {agent.status === 'running' || agent.status === 'working' ? <LoaderCircle className="h-3 w-3 animate-spin" /> : <Bot className="h-3 w-3" />}
            <span className="truncate">{agent.name}</span>
          </button>
        ))}
        <button type="button" onClick={onClose} className="ml-auto shrink-0 rounded p-2" style={{ color: 'var(--color-text-secondary)' }} title={translateCurrent("ui.text.b49757630201")} aria-label={translateCurrent("ui.text.b49757630201")}><X className="h-3.5 w-3.5" /></button>
      </div>
      <div className="flex min-h-0 flex-1 flex-col">
        <div className="shrink-0 px-5 pb-2 pt-3">
          <div className="flex items-center gap-2 text-xs" style={{ color: 'var(--color-text-secondary)' }}>{statusIcon}<span className="font-medium" style={{ color: 'var(--color-text-primary)' }}>{selected.name}</span><span>{selected.status === 'interrupted' ? translateCurrent('subagentTree.status.interrupted') : selected.status}</span>
            {canInterrupt && <button type="button" onClick={() => void controlAgent('interrupt')} disabled={operationPending} className="ml-auto flex shrink-0 items-center gap-1 rounded px-2 py-1 text-[11px] disabled:opacity-40" style={{ color: 'var(--color-accent)', backgroundColor: 'var(--color-bg-secondary)' }} title={translateCurrent('subagentTree.pause')} aria-label={translateCurrent('subagentTree.pause')}><Pause className="h-3 w-3" />{translateCurrent('subagentTree.pause')}</button>}
            {canStop && <button type="button" onClick={() => void stopAgent()} disabled={operationPending} className={`${canInterrupt ? '' : 'ml-auto '}flex shrink-0 items-center gap-1 rounded px-2 py-1 text-[11px] disabled:opacity-40`} style={{ color: 'var(--color-danger)', backgroundColor: 'rgba(239, 68, 68, 0.12)' }} title={translateCurrent('common.stop')} aria-label={translateCurrent('common.stop')}><Square className="h-3 w-3" />{translateCurrent('common.stop')}</button>}
          </div>
          {selected.current_task && <div className="mt-1 truncate text-[11px]" style={{ color: 'var(--color-text-secondary)' }} title={selected.current_task}>{oneLine(selected.current_task)}</div>}
          {snapshot?.model && <div className="mt-1 truncate text-[11px]" style={{ color: 'var(--color-text-secondary)' }} title={`${snapshot.providerName || snapshot.provider || ''} · ${snapshot.model}`}>{snapshot.providerName || snapshot.provider} · {snapshot.model}</div>}
          {pendingPermissionCount > 0 && <p role="status" className="mt-1 break-words text-[11px]" style={{ color: 'var(--color-warning)' }}>{`有 ${pendingPermissionCount} 个权限请求等待批准，请在弹出的权限窗口中处理`}</p>}
        </div>
        <div className="message-list-container min-h-0 flex-1 overflow-y-auto">
          <div className="transcript-column flex w-full flex-col px-5 pb-5 pt-2">
            {snapshot?.warnings?.map((warning, index) => <p key={`warning-${index}`} role="status" className="mb-2 break-words text-xs" style={{ color: 'var(--color-warning)' }}>{warning}</p>)}
            {budgetNote && <p role="status" className="mb-2 break-words text-xs" style={{ color: 'var(--color-warning)' }}>{budgetNote}</p>}
            {messages.map(message => <MessageItem key={message.id} message={message} readOnly sessionId={parentSessionId} />)}
            {selected.error && <p role={cancelledError?'status':'alert'} className="mb-2 break-words text-xs" style={{ color: cancelledError?'var(--color-text-secondary)':'var(--color-danger)' }}>{cancelledError?translateCurrent('stream.queryCancelled'):selected.error}</p>}
            {loadErrors[selected.id] && <p role="alert" className="mb-2 break-words text-xs" style={{ color: 'var(--color-danger)' }}>{loadErrors[selected.id]}</p>}
            {loadErrors[selected.id]?.includes('ownership migration') && <button type="button" disabled={sending} className="rounded px-3 py-2 text-xs" onClick={async () => {
              const agentId = selected.id; setSending(true);
              try { await invoke('claim_legacy_subagent_history', { agentId, parentSessionId }); await loadSnapshot(agentId); }
              catch (error) { setSendError(formatInvokeError(error)); }
              finally { setSending(false); }
            }}>{translateCurrent('subagentTree.claimLegacy')}</button>}
            {!messages.length && (selected.output || (selected.error&&!cancelledError)) && <pre className="whitespace-pre-wrap break-words" style={{ color: selected.error&&!cancelledError ? 'var(--color-danger)' : 'var(--color-text-primary)' }}>{cancelledError?selected.output:selected.error || selected.output}</pre>}
            {!messages.length && !selected.output && !selected.error && <div className="py-8 text-center text-xs" style={{ color: 'var(--color-text-secondary)' }}>{translateCurrent("ui.text.04d30b0de2ae")}</div>}
          </div>
        </div>
        {listError && <p role="alert" className="px-3 py-2 text-xs break-words" style={{ color: 'var(--color-danger)' }}>{listError}</p>}
        {sendError && <p role="alert" className="px-3 py-2 text-xs break-words" style={{ color: 'var(--color-danger)' }}>{sendError}</p>}
        {canResume && <div className="px-3 py-2 text-xs"><p>{translateCurrent(selected.status === 'interrupted' ? 'subagentTree.interrupted' : 'subagentTree.paused')}</p><button type="button" disabled={operationPending} className="mt-2 rounded px-3 py-2 disabled:opacity-40" style={{ color: 'var(--color-accent)', backgroundColor: 'var(--color-bg-secondary)' }} onClick={() => void controlAgent('resume')}>{translateCurrent('subagentTree.resume')}</button></div>}
        {!canSend && !canResume && <p className="px-3 py-2 text-xs" style={{ color: 'var(--color-text-secondary)' }}>{translateCurrent("ui.text.d0076ba38b71")}</p>}
        <SubagentComposer value={draft} model={apiByAgent[selected.id]?.model ?? snapshot?.model ?? undefined}
          profileId={apiByAgent[selected.id] ? apiByAgent[selected.id].profileId : snapshot?.profileId}
          provider={snapshot?.provider} providerName={snapshot?.providerName}
          disabled={!canSend} pending={operationPending} onChange={setDraft}
          onApiChange={choice => setApiByAgent(current => ({ ...current, [selected.id]: choice }))}
          onSend={() => void sendFollowup()} />
      </div>
    </aside>
  );
}

/** 子 agent 超预算但保留了成果时，运行时会在输出 JSON 里带上 budgetExceeded/budgetNote。 */
function parseBudgetNote(output?: string | null): string | null {
  if (!output || !output.includes('budgetExceeded')) return null;
  try {
    const parsed = JSON.parse(output) as { budgetExceeded?: boolean; budgetNote?: string };
    return parsed.budgetExceeded ? (parsed.budgetNote ?? null) : null;
  } catch {
    return null;
  }
}

/** 把多行任务描述折成一行（换行和连续空白合并为单个空格），配合 truncate 显示省略号。 */
function oneLine(value: string): string { return value.replace(/\s+/g, ' ').trim(); }
