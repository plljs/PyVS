import { registerSettingsEditor } from './settingsDrafts';
import { useEffect, useRef, useState } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { useI18n } from '../../i18n';
import { useSessionStore } from '../../stores/useSessionStore';
import { useConfigStore } from '../../stores/useConfigStore';
import { formatInvokeError } from '../../utils/errors';

interface Definition { id: string; name: string; agent_type: string; can_delete: boolean }

function Manager({ sessionId, workspace, onChanged }: { sessionId: string; workspace: string; onChanged: () => Promise<void> }) {
  const { t } = useI18n();
  const [id, setId] = useState('');
  const [description, setDescription] = useState('');
  const [prompt, setPrompt] = useState('');
  const [model, setModel] = useState('');
  const [source, setSource] = useState('project_settings');
  const [tools, setTools] = useState('Read\nGrep\nGlob');
  const [allTools, setAllTools] = useState(false);
  const [definitions, setDefinitions] = useState<Definition[]>([]);
  const [deleteId, setDeleteId] = useState('');
  const [confirmDelete, setConfirmDelete] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState('');
  const pending = useRef(false), alive = useRef(true);
  const context = { sessionId, workingDirectory: workspace };
  const read = async () => {
    const rows = await invoke<Definition[]>('list_agents', { sessionId });
    if (alive.current) setDefinitions(rows.filter(row => row.can_delete));
  };
  const run = async (action: () => Promise<void>, propagate = false) => {
    if (pending.current || !alive.current) return;
    pending.current = true; setBusy(true); setError('');
    try { await action(); }
    catch (failure) { if (alive.current) setError(formatInvokeError(failure)); if (propagate) throw failure; }
    finally { pending.current = false; if (alive.current) setBusy(false); }
  };
  useEffect(() => { alive.current = true; void run(read); return () => { alive.current = false; }; }, [sessionId, workspace]);
  const create = (propagate = false) => run(async () => {
    await invoke('save_created_agent', { ...context, draft: {
      agent_type: id.trim(), when_to_use: description.trim(), system_prompt: prompt.trim(),
      tools: allTools ? null : [...new Set(tools.split(/[\n,]/).map(tool => tool.trim()).filter(Boolean))],
      model: model.trim() || null, color: null, memory: null, source,
    } });
    if (!alive.current) return;
    setId(''); setDescription(''); setPrompt(''); setModel(''); await read();
    if (alive.current) await onChanged();
  }, propagate);
  const remove = () => run(async () => {
    if (!deleteId || !confirmDelete) return;
    await invoke('delete_agent_definition', { ...context, agentId: deleteId });
    if (!alive.current) return;
    setDeleteId(''); setConfirmDelete(false); await read();
    if (alive.current) await onChanged();
  });
  useEffect(() => registerSettingsEditor('agent-create', {
    dirty: Boolean(id || description || prompt || model),
    busy,
    validate: () => { if (!id.trim() || !description.trim() || prompt.trim().length < 20) throw new Error(t('settings.persistence.agentCreateInvalid')); },
    save: () => create(true),
    discard: () => { setId(''); setDescription(''); setPrompt(''); setModel(''); },
  }), [id, description, prompt, model, tools, allTools, source, busy, sessionId, workspace]);
  return <details className="space-y-3 rounded-xl border p-4 themed-border">
    <summary className="cursor-pointer text-sm font-medium">{t('agents.manageFiles')}</summary>
    {error && <p role="alert" className="break-words text-sm text-red-500">{error}</p>}
    <fieldset disabled={busy} className="space-y-2">
      <legend className="text-sm font-medium">{t('agents.createDefinition')}</legend>
      <input className="themed-input w-full" aria-label={t('agents.definitionId')} placeholder={t('agents.definitionId')} value={id} onChange={event => setId(event.target.value)} />
      <input className="themed-input w-full" aria-label={t('agents.whenToUse')} placeholder={t('agents.whenToUse')} value={description} onChange={event => setDescription(event.target.value)} />
      <textarea className="themed-input w-full" rows={5} aria-label={t('agents.definitionPrompt')} placeholder={t('agents.definitionPrompt')} value={prompt} onChange={event => setPrompt(event.target.value)} />
      <input className="themed-input w-full" aria-label={t('agents.optionalModel')} placeholder={t('agents.optionalModel')} value={model} onChange={event => setModel(event.target.value)} />
      <select className="themed-input w-full" aria-label={t('agents.definitionLocation')} value={source} onChange={event => setSource(event.target.value)}><option value="project_settings">{t('agents.projectDefinition')}</option><option value="user_settings">{t('agents.userDefinition')}</option></select>
      <label className="flex gap-2 text-sm"><input type="checkbox" checked={allTools} onChange={event => setAllTools(event.target.checked)} />{t('agents.allAllowedTools')}</label>
      {!allTools && <textarea className="themed-input w-full font-mono" rows={3} aria-label={t('agents.definitionTools')} placeholder={t('agents.definitionTools')} value={tools} onChange={event => setTools(event.target.value)} />}
      <button type="button" className="theme-button" disabled={!id.trim() || !description.trim() || prompt.trim().length < 20} onClick={() => void create()}>{t('agents.createDefinition')}</button>
    </fieldset>
    <fieldset disabled={busy} className="space-y-2 border-t pt-3 themed-border">
      <legend className="text-sm font-medium">{t('agents.deleteDefinition')}</legend>
      <select className="themed-input w-full" aria-label={t('agents.deleteDefinition')} value={deleteId} onChange={event => { setDeleteId(event.target.value); setConfirmDelete(false); }}><option value="">{t('agents.selectDefinition')}</option>{definitions.map(definition => <option key={definition.id} value={definition.id}>{definition.name} · {definition.agent_type}</option>)}</select>
      {deleteId && <label className="flex gap-2 text-sm"><input type="checkbox" checked={confirmDelete} onChange={event => setConfirmDelete(event.target.checked)} />{t('agents.confirmDefinitionDelete', { id: deleteId })}</label>}
      <div className="flex gap-2"><button type="button" className="theme-button" disabled={!deleteId || !confirmDelete} onClick={() => void remove()}>{t('agents.deleteDefinition')}</button><button type="button" className="theme-button" onClick={() => void run(read)}>{t('common.refresh')}</button></div>
    </fieldset>
  </details>;
}

export function AgentDefinitionManager({ onChanged }: { onChanged: () => Promise<void> }) {
  const session = useSessionStore(state => state.currentSession);
  const fallback = useConfigStore(state => state.config?.working_directory);
  const workspace = session?.working_directory || fallback;
  return session && workspace ? <Manager key={`${session.id}\0${workspace}`} sessionId={session.id} workspace={workspace} onChanged={onChanged} /> : null;
}
