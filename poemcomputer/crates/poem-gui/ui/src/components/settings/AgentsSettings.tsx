import { registerSettingsEditor } from './settingsDrafts';
import { translateCurrent, useI18n as useLocaleRefresh } from "../../i18n";
import { SettingsFieldHelp, SettingsHelpIcon } from './SettingsFieldHelp';
import { useSessionStore } from '../../stores/useSessionStore';
import { useState, useEffect, useCallback, useRef } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { useConfigStore, AgentConfig } from '../../stores/useConfigStore';
import { useUIStore } from '../../stores/useUIStore';
import { formatInvokeError } from '../../utils/errors';
import { AgentDefinitionManager } from './AgentDefinitionManager';
import { useI18n } from '../../i18n';
import {
  Activity,
  Bot,
  ListChecks,
  MessageSquare,
  RefreshCw,
  Save,
  Send,
  Settings2,
  Square,
  X,
} from 'lucide-react';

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

interface AgentSnapshot {
  total_workers: number;
  active_workers: number;
  completed_tasks: number;
  failed_tasks: number;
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

interface AgentDetail {
  status: AgentStatus;
  related_tasks: TaskInfo[];
}

const emptySnapshot: AgentSnapshot = {
  total_workers: 0,
  active_workers: 0,
  completed_tasks: 0,
  failed_tasks: 0,
};

export function AgentsSettings() {
  useLocaleRefresh();
  const sessionId = useSessionStore(state => state.currentSession?.id);
  const definitionRevision = useRef(0);
  const [definitionContext, setDefinitionContext] = useState<string | undefined>(undefined);
  const [definitionSessionId, setDefinitionSessionId] = useState<string | null>(null);
  const { config, loadConfig, saveConfigPatch } = useConfigStore();
  const { addToast } = useUIStore();
  const { t } = useI18n();
  const [agents, setAgents] = useState<AgentConfig[]>(config?.agents || []);
  const [runtimeAgents, setRuntimeAgents] = useState<AgentStatus[]>([]);
  const [tasks, setTasks] = useState<TaskInfo[]>([]);
  const [snapshot, setSnapshot] = useState<AgentSnapshot>(emptySnapshot);
  const [selectedDetail, setSelectedDetail] = useState<AgentDetail | null>(null);
  const [followup, setFollowup] = useState('');
  const [busy, setBusy] = useState(false);
  const [definitionError, setDefinitionError] = useState<string | null>(null);
  const [selectedDefinition, setSelectedDefinition] = useState<AgentConfig | null>(null);
  const [editedName, setEditedName] = useState('');
  const [editedPrompt, setEditedPrompt] = useState('');
  const [editedModel, setEditedModel] = useState('');
  const [useSessionModel, setUseSessionModel] = useState(true);
  const [savingDefinition, setSavingDefinition] = useState(false);

  const refreshDefinitions = useCallback(async () => {
    const revision = ++definitionRevision.current;
    setDefinitionError(null);
    try {
      const definitions = await invoke<AgentConfig[]>('list_agent_configs', { sessionId });
      if (revision !== definitionRevision.current || useSessionStore.getState().currentSession?.id !== sessionId) return;
      setAgents(definitions); setDefinitionContext(sessionId);
    } catch (error) {
      if (revision !== definitionRevision.current || useSessionStore.getState().currentSession?.id !== sessionId) return;
      setAgents([]);
      setDefinitionError(formatInvokeError(error));
    }
  }, [sessionId]);

  const runtimeRevision = useRef(0);
  const detailRevision = useRef(0);
  const refreshRuntime = useCallback(async () => {
    const revision = ++runtimeRevision.current;
    const owner = useSessionStore.getState().currentSession?.id;
    try {
      const [statuses, snapshotData, taskList] = await Promise.all([
        invoke<AgentStatus[]>('get_all_agent_status'),
        invoke<AgentSnapshot>('get_agent_snapshot'),
        invoke<TaskInfo[]>('list_tasks'),
      ]);
      if (revision !== runtimeRevision.current || owner !== useSessionStore.getState().currentSession?.id) return;
      setRuntimeAgents(statuses);
      setSnapshot(snapshotData);
      setTasks(taskList);
    } catch (error) {
      console.error('Failed to load agent runtime state:', error);
      const message = formatInvokeError(error);
      addToast({ type: 'error', message: t('agents.loadRuntimeFailed', { error: message }) });
    }
  }, [addToast]);

  useEffect(() => {
    setSelectedDefinition(null);
    setDefinitionContext(undefined);
    setAgents([]);
    loadConfig().catch(error => {
      console.error('Failed to refresh runtime agent definitions:', error);
    });
    void refreshDefinitions();
    refreshRuntime();
    const interval = window.setInterval(refreshRuntime, 3000);
    return () => window.clearInterval(interval);
  }, [loadConfig, refreshDefinitions, refreshRuntime]);

  const openDetail = async (agent: AgentStatus) => {
    const revision = ++detailRevision.current;
    try {
      const detail = await invoke<AgentDetail>('get_agent_detail', { agentId: agent.id, parentSessionId: agent.session_id });
      if (revision === detailRevision.current) setSelectedDetail(detail);
    } catch (error) {
      addToast({ type: 'error', message: t('agents.detailLoadFailed', { error: formatInvokeError(error) }) });
    }
  };

  const continueWorker = async () => {
    if (!selectedDetail || !followup.trim() || busy) return;
    setBusy(true);
    try {
      await invoke('continue_agent_worker', {
        workerId: selectedDetail.status.id,
        parentSessionId: selectedDetail.status.session_id,
        message: followup.trim(),
      });
      setFollowup('');
      await openDetail(selectedDetail.status);
      await refreshRuntime();
    } catch (error) {
      addToast({ type: 'error', message: t('agents.sendFailed', { error: formatInvokeError(error) }) });
    } finally {
      setBusy(false);
    }
  };

  const stopWorker = async (agent: AgentStatus) => {
    if (busy) return;
    setBusy(true);
    try {
      await invoke('stop_agent_worker', { workerId: agent.id, parentSessionId: agent.session_id });
      await refreshRuntime();
      setSelectedDetail(null);
    } catch (error) {
      addToast({ type: 'error', message: t('agents.stopFailed', { error: formatInvokeError(error) }) });
    } finally {
      setBusy(false);
    }
  };

  const activeAgents = runtimeAgents.filter(agent => ['running', 'working', 'pending', 'waiting_for_message', 'waiting'].includes(agent.status));

  const openDefinitionSettings = (agent: AgentConfig) => {
    if (definitionContext !== sessionId) { void refreshDefinitions(); return; }
    setDefinitionSessionId(useSessionStore.getState().currentSession?.id || null);
    setSelectedDefinition(agent);
    setEditedName(agent.name);
    setEditedPrompt(agent.system_prompt);
    setUseSessionModel(agent.model === 'inherit');
    setEditedModel(agent.model === 'inherit' ? '' : agent.model);
  };

  const saveDefinition = async (propagate = false) => {
    if (!selectedDefinition || !config || !editedName.trim() || !editedPrompt.trim()) return;
    const workspace = useSessionStore.getState().sessions.find(session => session.id === definitionSessionId)?.working_directory || config.working_directory;
    if (useSessionStore.getState().currentSession?.id !== (definitionSessionId || undefined)) { if (propagate) throw new Error(t('settings.persistence.staleEditor')); return; }
    setSavingDefinition(true);
    try {
      await invoke('save_agent_override', {
        sessionId: definitionSessionId,
        draft: {
          agent_id: selectedDefinition.id,
          model: useSessionModel ? null : editedModel.trim() || null,
          use_session_model: useSessionModel,
          system_prompt: editedPrompt,
        },
      });
      await saveConfigPatch({
        agent_display_names: { [selectedDefinition.id]: editedName.trim() },
      }, workspace);
      await refreshDefinitions();
      setSelectedDefinition(null);
      addToast({ type: 'success', message: translateCurrent("ui.text.26efcd331323") });
    } catch (error) {
      addToast({ type: 'error', message: translateCurrent("ui.text.888feaec2445", { p0: formatInvokeError(error) }) });
      if (propagate) throw error;
    } finally {
      setSavingDefinition(false);
    }
  };

  const definitionDirty = Boolean(selectedDefinition && (editedName !== selectedDefinition.name || editedPrompt !== selectedDefinition.system_prompt || (useSessionModel ? 'inherit' : editedModel) !== selectedDefinition.model));
  useEffect(() => registerSettingsEditor('agent-override', {
    dirty: definitionDirty,
    busy: savingDefinition,
    validate: () => { if (!editedName.trim() || !editedPrompt.trim()) throw new Error(t('settings.persistence.agentInvalid')); },
    save: () => saveDefinition(true),
    discard: () => { setSelectedDefinition(null); },
  }), [definitionDirty, selectedDefinition, editedName, editedPrompt, editedModel, useSessionModel, definitionSessionId, savingDefinition]);

  return (
    <div className="space-y-5">
      <div className="flex items-center justify-between gap-3">
        <div>
          <h3 className="text-lg font-semibold" style={{ color: 'var(--color-text-primary)' }}>{t('agents.title')}<SettingsHelpIcon helpId="AgentsSettings:section0" /></h3>
          <p className="text-xs mt-1" style={{ color: 'var(--color-text-secondary)' }}>
            {t('agents.description')}
          </p>
        </div>
        <SettingsFieldHelp helpId="AgentsSettings:action0" choice><button
          onClick={refreshRuntime}
          className="inline-flex items-center gap-1 px-3 py-1.5 rounded-lg text-sm"
          style={{ backgroundColor: 'var(--color-bg-main)', color: 'var(--color-text-secondary)' }}
        >
          <RefreshCw className="w-4 h-4" />
          {t('common.refresh')}
        </button></SettingsFieldHelp>
      </div>

      <section className="space-y-3">
        <div className="grid grid-cols-2 gap-3">
          <Metric label={t('agents.totalWorkers')} value={snapshot.total_workers} />
          <Metric label={t('agents.activeWorkers')} value={snapshot.active_workers} />
          <Metric label={t('agents.completedWorkers')} value={snapshot.completed_tasks} />
          <Metric label={t('agents.failedWorkers')} value={snapshot.failed_tasks} danger={snapshot.failed_tasks > 0} />
        </div>

        <div className="space-y-2">
          <div className="flex items-center gap-2 text-sm font-medium" style={{ color: 'var(--color-text-primary)' }}>
            <Bot className="w-4 h-4" style={{ color: 'var(--color-accent)' }} />
            {t('agents.activeTitle')}
          </div>
          {activeAgents.length === 0 ? (
            <div className="p-3 rounded-lg text-sm" style={{ backgroundColor: 'var(--color-bg-main)', color: 'var(--color-text-secondary)' }}>
              {t('agents.noActive')}
            </div>
          ) : (
            <div className="space-y-2">
              {activeAgents.map(agent => (
                <button
                  key={agent.id}
                  onClick={() => openDetail(agent)}
                  className="w-full text-left p-3 rounded-lg transition-all"
                  style={{ backgroundColor: 'var(--color-bg-main)', border: '1px solid var(--color-border)' }}
                >
                  <div className="flex items-center justify-between gap-3">
                    <div className="min-w-0">
                      <div className="flex items-center gap-2">
                        <span className="font-medium truncate" style={{ color: 'var(--color-text-primary)' }}>{agent.name}</span>
                        <StatusPill status={agent.status} />
                      </div>
                      <div className="text-xs mt-1 truncate" style={{ color: 'var(--color-text-secondary)' }}>
                        {agent.current_task || agent.role || agent.id}
                      </div>
                    </div>
                    <MessageSquare className="w-4 h-4 shrink-0" style={{ color: 'var(--color-text-secondary)' }} />
                  </div>
                  {agent.progress && (
                    <div className="flex flex-wrap gap-3 mt-2 text-xs" style={{ color: 'var(--color-text-secondary)' }}>
                      <span>{t('agents.toolCount', { count: agent.progress.tool_use_count })}</span>
                      <span>Tokens {agent.progress.token_count}</span>
                      <span className="truncate">{t('agents.lastActivity', { value: agent.progress.last_activity })}</span>
                    </div>
                  )}
                </button>
              ))}
            </div>
          )}
        </div>

        <div className="space-y-2">
          <div className="flex items-center gap-2 text-sm font-medium" style={{ color: 'var(--color-text-primary)' }}>
            <ListChecks className="w-4 h-4" style={{ color: 'var(--color-accent)' }} />
            {t('agents.planList')}
          </div>
          {tasks.length === 0 ? (
            <div className="p-3 rounded-lg text-sm" style={{ backgroundColor: 'var(--color-bg-main)', color: 'var(--color-text-secondary)' }}>
              {t('agents.noPlans')}
            </div>
          ) : (
            <div className="space-y-2">
              {tasks.slice(0, 8).map(task => (
                <div key={task.id} className="p-3 rounded-lg" style={{ backgroundColor: 'var(--color-bg-main)', border: '1px solid var(--color-border)' }}>
                  <div className="flex items-center justify-between gap-3">
                    <div className="min-w-0">
                      <div className="text-sm font-medium truncate" style={{ color: 'var(--color-text-primary)' }}>{task.title}</div>
                      <div className="text-xs mt-1 truncate" style={{ color: 'var(--color-text-secondary)' }}>
                        {t('agents.planExecutor', { value: task.assigned_agent || t('common.unassigned') })} · {task.updated_at || '-'}
                      </div>
                    </div>
                    <span className="text-xs shrink-0" style={{ color: 'var(--color-text-secondary)' }}>{task.status}</span>
                  </div>
                  <div className="mt-2 h-1.5 rounded overflow-hidden" style={{ backgroundColor: 'var(--color-bg-canvas)' }}>
                    <div className="h-full" style={{ width: `${Math.max(0, Math.min(100, task.progress))}%`, backgroundColor: 'var(--color-accent)' }} />
                  </div>
                  {task.description && (
                    <div className="text-xs mt-2" style={{ color: 'var(--color-text-secondary)' }}>{task.description}</div>
                  )}
                </div>
              ))}
            </div>
          )}
        </div>
      </section>

      <section className="space-y-3 pt-4" style={{ borderTop: '1px solid var(--color-border)' }}>
        <AgentDefinitionManager onChanged={refreshDefinitions} />
        <div className="flex items-center justify-between">
          <h4 className="text-sm font-semibold" style={{ color: 'var(--color-text-primary)' }}>{t('agents.runtimeDefinitions')}<SettingsHelpIcon helpId="AgentsSettings:section1" /></h4>
        </div>

        <div className="space-y-3">
          {(definitionError || config?.runtime_diagnostics?.length) && (
            <div className="rounded-lg p-3 text-xs" style={{ backgroundColor: 'rgba(239, 68, 68, 0.1)', color: 'var(--color-danger)' }}>
              {[definitionError, ...(config?.runtime_diagnostics || [])].filter(Boolean).join('\n')}
            </div>
          )}
          {agents.length === 0 && !definitionError ? (
            <div className="p-3 rounded-lg text-sm" style={{ backgroundColor: 'var(--color-bg-main)', color: 'var(--color-text-secondary)' }}>
              {t('agents.noRuntimeDefinitions')}
            </div>
          ) : agents.map(agent => (
            <SettingsFieldHelp helpId="AgentsSettings:action2" key={agent.id} choice><button key={agent.id} onClick={() => openDefinitionSettings(agent)} className="w-full text-left p-4 rounded-lg transition-colors" style={{ backgroundColor: 'var(--color-bg-main)', border: '1px solid var(--color-border)' }}>
              <div className="flex items-center justify-between mb-2 gap-3">
                <div className="flex items-center gap-2 min-w-0">
                  <span className="font-medium truncate" style={{ color: 'var(--color-text-primary)' }}>{agent.name}</span>
                  <span
                    className="text-xs px-2 py-0.5 rounded shrink-0"
                    style={{
                      backgroundColor: agent.enabled ? 'rgba(16, 185, 129, 0.1)' : 'rgba(239, 68, 68, 0.1)',
                      color: agent.enabled ? 'var(--color-success)' : 'var(--color-danger)',
                    }}
                  >
                    {agent.enabled ? t('common.enabled') : t('common.disabled')}
                  </span>
                </div>
                <Settings2 className="w-4 h-4 shrink-0" style={{ color: 'var(--color-text-secondary)' }} />
              </div>
              <div className="text-xs" style={{ color: 'var(--color-text-secondary)' }}>
                {t('agents.model')}: {agent.model}
              </div>
              {agent.system_prompt && (
                <div className="text-xs mt-1 truncate" style={{ color: 'var(--color-text-secondary)' }}>
                  {agent.system_prompt}
                </div>
              )}
            </button></SettingsFieldHelp>
          ))}
        </div>
      </section>

      {selectedDefinition && (
        <div className="fixed inset-0 flex items-center justify-center p-4 modal-overlay" style={{ zIndex: 9010 }} onClick={() => setSelectedDefinition(null)}>
          <div className="modal-content modal-surface glass-dialog w-full max-w-2xl p-5 overlay-scroll" onClick={event => event.stopPropagation()}>
            <div className="flex items-center justify-between gap-3 mb-4">
              <div>
                <h4 className="text-lg font-semibold" style={{ color: 'var(--color-text-primary)' }}>{translateCurrent("ui.text.263c6e28e7ae")}<SettingsHelpIcon helpId="AgentsSettings:section2" /></h4>
                <div className="text-xs mt-1" style={{ color: 'var(--color-text-secondary)' }}>{selectedDefinition.id}</div>
              </div>
              <button onClick={() => setSelectedDefinition(null)} className="p-2 rounded-lg" title={translateCurrent("ui.text.3fd47edce45b")}><X className="w-5 h-5" style={{ color: 'var(--color-text-secondary)' }} /></button>
            </div>
            <div className="space-y-4">
              <label className="block text-sm" style={{ color: 'var(--color-text-primary)' }}>{translateCurrent("ui.text.a98585871c53")} <SettingsFieldHelp helpId="AgentsSettings:0"><input value={editedName} onChange={event => setEditedName(event.target.value)} className="themed-input mt-1" /></SettingsFieldHelp>
              </label>
              <div>
                <div className="text-sm mb-2" style={{ color: 'var(--color-text-primary)' }}>{translateCurrent("ui.text.c98e118e0a43")}</div>
                <label className="flex items-center gap-2 text-sm" style={{ color: 'var(--color-text-secondary)' }}>
                  <SettingsFieldHelp helpId="AgentsSettings:1"><input type="checkbox" checked={useSessionModel} onChange={event => setUseSessionModel(event.target.checked)} /></SettingsFieldHelp>
                   {translateCurrent("ui.text.0936b763298a")}{config?.model || 'inherit'}）
                </label>
                {!useSessionModel && <SettingsFieldHelp helpId="AgentsSettings:2"><input value={editedModel} onChange={event => setEditedModel(event.target.value)} className="themed-input mt-2" placeholder={translateCurrent("ui.text.0c5f7a7ef663")} /></SettingsFieldHelp>}
              </div>
              <label className="block text-sm" style={{ color: 'var(--color-text-primary)' }}>{translateCurrent("ui.text.0894b78b866e")} <SettingsFieldHelp helpId="AgentsSettings:3"><textarea value={editedPrompt} onChange={event => setEditedPrompt(event.target.value)} rows={12} className="themed-input resize-y mt-1" /></SettingsFieldHelp>
              </label>
              <div className="flex justify-end gap-2 pt-2">
                <button onClick={() => setSelectedDefinition(null)} className="px-4 py-2 rounded-lg" style={{ backgroundColor: 'var(--color-bg-main)', color: 'var(--color-text-secondary)' }}>{translateCurrent("ui.text.2cd0f3be8738")}</button>
                <SettingsFieldHelp helpId="AgentsSettings:action3" choice><button onClick={() => void saveDefinition()} disabled={savingDefinition || !editedName.trim() || !editedPrompt.trim()} className="inline-flex items-center gap-2 themed-btn-primary disabled:opacity-50"><Save className="w-4 h-4" />{savingDefinition ? translateCurrent("ui.text.917b1c1f18d0") : translateCurrent("ui.text.c8550237ba70")}</button></SettingsFieldHelp>
              </div>
            </div>
          </div>
        </div>
      )}

      {selectedDetail && (
        <div
          className="fixed inset-0 flex items-center justify-center p-4 modal-overlay"
          style={{ zIndex: 9010 }}
          onClick={() => setSelectedDetail(null)}
        >
          <div className="modal-content modal-surface glass-dialog w-full max-w-2xl p-5 overlay-scroll" onClick={e => e.stopPropagation()}>
            <div className="flex items-center justify-between gap-3 mb-4">
              <div className="min-w-0">
                <h4 className="text-lg font-semibold truncate" style={{ color: 'var(--color-text-primary)' }}>{selectedDetail.status.name}</h4>
                <div className="flex items-center gap-2 mt-1">
                  <StatusPill status={selectedDetail.status.status} />
                  <span className="text-xs" style={{ color: 'var(--color-text-secondary)' }}>{selectedDetail.status.id}</span>
                </div>
              </div>
              <button onClick={() => setSelectedDetail(null)} className="p-2 rounded-lg">
                <X className="w-5 h-5" style={{ color: 'var(--color-text-secondary)' }} />
              </button>
            </div>

            <div className="space-y-4">
              <div className="grid grid-cols-2 gap-3 text-sm">
                <Metric label={t('agents.unreadMessages')} value={selectedDetail.status.unread_count || 0} />
                <Metric label={t('agents.pendingMessages')} value={selectedDetail.status.pending_messages || 0} />
              </div>

              {selectedDetail.status.current_task && (
                <div className="glass-inset p-3 rounded-lg text-sm">
                  {t('agents.currentWork', { value: selectedDetail.status.current_task })}
                </div>
              )}

              {selectedDetail.status.progress && (
                <div className="glass-inset p-3 rounded-lg space-y-2">
                  <div className="flex items-center gap-2 text-sm font-medium">
                    <Activity className="w-4 h-4" style={{ color: 'var(--color-accent)' }} />
                    {t('agents.progress')}
                  </div>
                  <div className="grid grid-cols-2 gap-2 text-sm" style={{ color: 'var(--color-text-secondary)' }}>
                    <div>{t('agents.toolCalls', { count: selectedDetail.status.progress.tool_use_count })}</div>
                    <div>Tokens: {selectedDetail.status.progress.token_count}</div>
                    <div className="col-span-2">{t('agents.lastActivity', { value: selectedDetail.status.progress.last_activity })}</div>
                  </div>
                  {selectedDetail.status.progress.recent_activities.length > 0 && (
                    <div className="space-y-1">
                      {selectedDetail.status.progress.recent_activities.map((activity, index) => (
                        <div key={`${activity}-${index}`} className="glass-chip text-xs p-2 rounded" style={{ color: 'var(--color-text-secondary)' }}>
                          {activity}
                        </div>
                      ))}
                    </div>
                  )}
                </div>
              )}

              {selectedDetail.related_tasks.length > 0 && (
                <div className="space-y-2">
                  <div className="text-sm font-medium" style={{ color: 'var(--color-text-primary)' }}>{t('agents.relatedTasks')}</div>
                  {selectedDetail.related_tasks.map(task => (
                    <div key={task.id} className="glass-inset p-3 rounded-lg">
                      <div className="flex items-center justify-between gap-2">
                        <span className="text-sm font-medium truncate">{task.title}</span>
                        <span className="text-xs" style={{ color: 'var(--color-text-secondary)' }}>{task.status}</span>
                      </div>
                      <div className="mt-2 h-1.5 rounded overflow-hidden" style={{ backgroundColor: 'var(--color-bg-main)' }}>
                        <div className="h-full" style={{ width: `${Math.max(0, Math.min(100, task.progress))}%`, backgroundColor: 'var(--color-accent)' }} />
                      </div>
                      {task.description && <div className="text-xs mt-2" style={{ color: 'var(--color-text-secondary)' }}>{task.description}</div>}
                    </div>
                  ))}
                </div>
              )}

              {selectedDetail.status.output && (
                <div>
                  <div className="text-sm font-medium mb-2" style={{ color: 'var(--color-text-primary)' }}>{t('agents.output')}</div>
                  <pre className="glass-inset text-xs p-3 rounded whitespace-pre-wrap overflow-auto max-h-48" style={{ color: 'var(--color-text-primary)' }}>
                    {selectedDetail.status.output}
                  </pre>
                </div>
              )}

              {selectedDetail.status.error && (
                <div className="p-3 rounded text-sm" style={{ backgroundColor: 'rgba(239, 68, 68, 0.1)', color: 'var(--color-danger)' }}>
                  {selectedDetail.status.error}
                </div>
              )}

              <div className="space-y-2 pt-2" style={{ borderTop: '1px solid var(--color-border)' }}>
                <SettingsFieldHelp helpId="AgentsSettings:4"><textarea
                  value={followup}
                  onChange={e => setFollowup(e.target.value)}
                  rows={3}
                  className="themed-input resize-none"
                  placeholder={t('agents.followupPlaceholder')}
                /></SettingsFieldHelp>
                <div className="flex gap-2">
                  <SettingsFieldHelp helpId="AgentsSettings:action4" choice><button
                    onClick={continueWorker}
                    disabled={busy || !followup.trim()}
                    className="flex-1 inline-flex items-center justify-center gap-2 themed-btn-primary disabled:opacity-50"
                  >
                    <Send className="w-4 h-4" />
                    {t('common.continue')}
                  </button></SettingsFieldHelp>
                  <SettingsFieldHelp helpId="AgentsSettings:action5" choice><button
                    onClick={() => stopWorker(selectedDetail.status)}
                    disabled={busy || !['running', 'working', 'pending'].includes(selectedDetail.status.status)}
                    className="inline-flex items-center justify-center gap-2 px-4 py-2 rounded-lg disabled:opacity-50"
                    style={{ backgroundColor: 'rgba(239, 68, 68, 0.12)', color: 'var(--color-danger)' }}
                  >
                    <Square className="w-4 h-4" />
                    {t('common.stop')}
                  </button></SettingsFieldHelp>
                </div>
              </div>
            </div>
          </div>
        </div>
      )}
    </div>
  );
}

function Metric({ label, value, danger = false }: { label: string; value: number; danger?: boolean }) {
  useLocaleRefresh();
  return (
    <div className="p-3 rounded-lg" style={{ backgroundColor: 'var(--color-bg-main)', border: '1px solid var(--color-border)' }}>
      <div className="text-xs" style={{ color: 'var(--color-text-secondary)' }}>{label}</div>
      <div className="text-lg font-semibold mt-1" style={{ color: danger ? 'var(--color-danger)' : 'var(--color-text-primary)' }}>{value}</div>
    </div>
  );
}

function StatusPill({ status }: { status: string }) {
  useLocaleRefresh();
  const colors: Record<string, string> = {
    running: 'var(--color-success)',
    working: 'var(--color-success)',
    pending: 'var(--color-warning)',
    failed: 'var(--color-danger)',
    finished: 'var(--color-accent)',
    idle: 'var(--color-text-secondary)',
  };
  const color = colors[status] || 'var(--color-text-secondary)';
  return (
    <span className="text-[11px] px-2 py-0.5 rounded-full" style={{ color, backgroundColor: `${color}1f` }}>
      {status === 'interrupted' ? translateCurrent('subagentTree.status.interrupted') : status}
    </span>
  );
}
