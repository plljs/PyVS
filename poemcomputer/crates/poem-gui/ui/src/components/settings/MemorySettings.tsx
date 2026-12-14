import { formatInvokeError } from '../../utils/errors';
import { translateCurrent, useI18n as useLocaleRefresh } from "../../i18n";
import { SettingsFieldHelp, SettingsHelpIcon } from './SettingsFieldHelp';
import { MemosDependenciesSettings } from './MemosDependenciesSettings';
import { useEffect, useMemo, useState } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { useConfigStore } from '../../stores/useConfigStore';
import { MemoryEventLog } from './MemoryEventLog';
import { MemoryRecords } from './MemoryRecords';
import { ActivationMemorySettings } from './ActivationMemorySettings';

export function MemorySettings() {
  const { t } = useLocaleRefresh();
  const { config, updateConfig } = useConfigStore();
  const [pending, setPending] = useState<'native' | 'memos' | null>(null);
  const [migrate, setMigrate] = useState(true);
  const [progress, setProgress] = useState<'idle' | 'preparing' | 'migrating' | 'switching' | 'done' | 'error'>('idle');
  const [message, setMessage] = useState('');
  const [indexMessage, setIndexMessage] = useState('');
  const [dreamEvents, setDreamEvents] = useState<Array<[number, unknown]>>([]);
  const roleModels = config?.runtime_preferences?.memos_llm_roles || {};
  const [apiProfiles, setApiProfiles] = useState<Array<{name?:string;provider?:string;model?:string;models?:string[]}>>([]);
  const [reasoningLevels, setReasoningLevels] = useState<string[]>([]);
  const [roleProviders, setRoleProviders] = useState<Record<string,string>>({});
  useEffect(() => { void invoke<Array<{name?:string;provider?:string;model?:string;models?:string[]}>>('list_api_profiles').then(setApiProfiles).catch(() => setApiProfiles([])); }, []);
  useEffect(() => { if (!config?.model?.trim()) { setReasoningLevels([]); return; } void invoke<string[]>('reasoning_effort_levels', { model: config.model }).then(setReasoningLevels).catch(() => setReasoningLevels([])); }, [config?.model]);
  const providerChoices = useMemo(() => {
    const result = new Map<string, {provider:string;models:string[]}>();
    for (const profile of apiProfiles) {
      const provider = profile.name?.trim() || profile.provider?.trim() || '当前供应商';
      const models = [profile.model, ...(profile.models || [])].filter((value): value is string => !!value?.trim()).map(value => value.trim());
      const current = result.get(provider) || {provider, models:[]};
      current.models = [...new Set([...current.models, ...models])]; result.set(provider, current);
    }
    if (config?.model?.trim() && !result.has('当前配置')) result.set('当前配置', {provider:'当前配置', models:[config.model.trim()]});
    return [...result.values()].sort((a,b) => a.provider.localeCompare(b.provider));
  }, [apiProfiles, config?.model]);
  const modelsFor = (provider:string) => providerChoices.find(item => item.provider === provider)?.models || [];

  if (!config) return null;
  const mode = config.memory_mode || 'native';
  const scheduler = { enabled: false, top_k: 5, capacity: 30, retention: 5, retrieval_interval: 300, ...config.memory_scheduler };
  const close = () => { if (!busy) { setPending(null); setProgress('idle'); setMessage(''); } };
  const confirm = async () => {
    if (!pending) return;
    const workspace = useConfigStore.getState().settingsWorkspace || config.working_directory;
    try {
      setProgress('preparing'); setMessage(translateCurrent("ui.text.c952becf28ce"));
      if (migrate || pending === 'memos') { setProgress('migrating'); setMessage(pending === 'memos' ? translateCurrent("ui.text.21b9b1bdefc9") : translateCurrent("ui.text.e916664f3993")); const count = await invoke<number>('migrate_memory_records', { targetMode: pending, migrate, workingDirectory: workspace }); setMessage(migrate ? translateCurrent("ui.text.383fa18eeec4", { p0: count }) : translateCurrent("ui.text.a9dcd9a3e851")); }
      setProgress('switching'); setMessage(translateCurrent("ui.text.52d14345bddd"));
      await useConfigStore.getState().saveConfigPatch({ memory_mode: pending }, workspace);
      setProgress('done'); setMessage(translateCurrent("ui.text.8aca7c86b068"));
    } catch (error) { console.error(error); setProgress('error'); setMessage(translateCurrent("ui.text.d3b3ffa3cf9d", { p0: formatInvokeError(error) })); }
  };
  const workspace = useConfigStore.getState().settingsWorkspace || config?.working_directory;
  const rebuildIndex = async () => { try { setIndexMessage('Rebuilding memory index...'); setIndexMessage(await invoke<string>('rebuild_memory_index', { workingDirectory: workspace })); } catch (error) { setIndexMessage(formatInvokeError(error)); } };
  const refreshDream = async () => { try { setDreamEvents(await invoke<Array<[number, unknown]>>('get_dream_status', { limit: 50, workingDirectory: workspace })); } catch (error) { setIndexMessage(formatInvokeError(error)); } };
  const busy = ['preparing', 'migrating', 'switching'].includes(progress);
  return <section className="space-y-5">

    <section className="space-y-3 rounded-xl border p-4" style={{ borderColor: 'var(--color-border)' }}>
      <h3 className="font-medium">{t('memory.roles.title')}<SettingsHelpIcon helpId="MemorySettings:roles" /></h3>
      <div className="grid gap-2 text-xs opacity-70 md:grid-cols-[minmax(0,0.9fr)_minmax(0,1.3fr)_minmax(0,0.8fr)]"><span>{t('memory.roles.provider')}</span><span>{t('memory.roles.model')}</span><span>{t('memory.roles.thinking')}</span></div>
      {(['dream', 'organize', 'reason', 'parse'] as const).map(role => { const selectedModel=roleModels[role] || ''; const provider=roleProviders[role] || providerChoices.find(item => item.models.includes(selectedModel))?.provider || providerChoices[0]?.provider || ''; const models=modelsFor(provider); return <div key={role} className="grid items-center gap-2 md:grid-cols-[minmax(0,0.9fr)_minmax(0,1.3fr)_minmax(0,0.8fr)]"><label className="text-sm">{t(`memory.roles.${role}`)}<SettingsFieldHelp helpId={`MemorySettings:role.${role}`}><select aria-label={`${t(`memory.roles.${role}`)} ${t('memory.roles.provider')}`} className="theme-input mt-1 w-full" value={provider} onChange={e => { const next=e.target.value; setRoleProviders(previous=>({...previous,[role]:next})); const first=modelsFor(next)[0] || ''; updateConfig({runtime_preferences:{memos_llm_roles:{...roleModels,[role]:first}}}); }}>{providerChoices.map(item => <option key={item.provider} value={item.provider}>{item.provider}</option>)}</select></SettingsFieldHelp></label><label className="text-sm"><span className="sr-only">{t(`memory.roles.${role}`)} {t('memory.roles.model')}</span><SettingsFieldHelp helpId={`MemorySettings:role.${role}`}><select aria-label={`${t(`memory.roles.${role}`)} ${t('memory.roles.model')}`} className="theme-input mt-1 w-full" value={selectedModel} onChange={e => updateConfig({runtime_preferences:{memos_llm_roles:{...roleModels,[role]:e.target.value}}})}><option value="">{t('memory.roles.default')}</option>{models.map(model => <option key={model} value={model}>{model}</option>)}</select></SettingsFieldHelp></label><label className="text-sm"><span className="sr-only">{t(`memory.roles.${role}`)} {t('memory.roles.thinking')}</span><SettingsFieldHelp helpId="MemorySettings:role.thinking"><select aria-label={`${t(`memory.roles.${role}`)} ${t('memory.roles.thinking')}`} className="theme-input mt-1 w-full" value={config.custom_reasoning_effort || ''} onChange={e => updateConfig({custom_reasoning_effort:e.target.value || null})}><option value="">{t('memory.roles.defaultThinking')}</option>{(reasoningLevels.length ? reasoningLevels : ['low','medium','high']).map(level => <option key={level} value={level}>{level}</option>)}</select></SettingsFieldHelp></label></div>; })}
      <p className="text-xs opacity-70">{t('memory.roles.description')}</p>
      <p className="text-xs opacity-70">{translateCurrent('settings.persistence.footerSaveHelp')}</p>
    </section>
    <h2 className="text-lg font-semibold">{translateCurrent("ui.text.a42f1fdb3725")}<SettingsHelpIcon helpId="MemorySettings:section0" /></h2>
    <p className="text-sm" style={{ color: 'var(--color-text-secondary)' }}>{translateCurrent("ui.text.9f5d1d14493c")}{mode}{translateCurrent("ui.text.12067773316e")}</p>
    <div className="flex flex-col gap-3 rounded-xl border p-4 sm:flex-row sm:items-center sm:justify-between" style={{ borderColor: 'var(--color-border)' }}>
      <div><strong>{translateCurrent("ui.text.3f6fa363629f")}</strong><p className="mt-1 text-sm" style={{ color: 'var(--color-text-secondary)' }}>{translateCurrent("ui.text.cb698b8eff26")}</p></div>
      <SettingsFieldHelp helpId="MemorySettings:0"><select aria-label={translateCurrent("ui.text.3f6fa363629f")} className="theme-input min-w-32" value={mode} onChange={e => { const next = e.target.value as 'native' | 'memos'; if (next !== mode) { setMigrate(true); setProgress('idle'); setPending(next); } }}><option value="memos">memos</option><option value="native">native</option></select></SettingsFieldHelp>
    </div>
    {mode === 'native' ? <div className="rounded-xl border p-4" style={{ borderColor: 'var(--color-border)' }}><h3 className="font-medium">{translateCurrent("ui.text.c808a3cba37a")}<SettingsHelpIcon helpId="MemorySettings:section1" /></h3><p className="mt-2 text-sm">{translateCurrent("ui.text.f462b1fd26d4")}</p><label className="mt-3 flex gap-2"><SettingsFieldHelp helpId="MemorySettings:1"><input type="checkbox" checked={config.native_memory_enabled ?? false} onChange={e => updateConfig({ native_memory_enabled: e.target.checked })} /></SettingsFieldHelp>{translateCurrent("ui.text.d946fb33d495")}</label><label className="mt-3 block text-sm">{translateCurrent("ui.text.cef587c2ae17")}<SettingsFieldHelp helpId="MemorySettings:2"><input className="theme-input mt-1 w-full" placeholder={translateCurrent("ui.text.5f3d2bde2fec")} value={config.native_memory_directory || ''} onChange={e => updateConfig({ native_memory_directory: e.target.value || null })} /></SettingsFieldHelp></label></div> : <>
      <div className="space-y-3 rounded-xl border p-4" style={{ borderColor: 'var(--color-border)' }}><h3 className="font-medium">{translateCurrent("ui.text.bd2a5bc9dda5")}<SettingsHelpIcon helpId="MemorySettings:section2" /></h3><label className="flex gap-2"><SettingsFieldHelp helpId="MemorySettings:3"><input type="checkbox" checked={scheduler.enabled} onChange={e => updateConfig({ memory_scheduler: { enabled: e.target.checked } })} /></SettingsFieldHelp>{translateCurrent("ui.text.063518112dcb")}</label><div className="grid grid-cols-2 gap-3">{(['top_k', 'capacity', 'retention', 'retrieval_interval'] as const).map(key => <label className="text-sm" key={key}>{key}<SettingsFieldHelp helpId="MemorySettings:4" detailId={`memory.scheduler.${key}`}><input type="number" className="theme-input mt-1 w-full" value={scheduler[key]} min={key === 'retrieval_interval' ? 0 : 1} onChange={e => { if (Number.isFinite(e.target.valueAsNumber) && (key === 'retrieval_interval' ? e.target.valueAsNumber >= 0 : Number.isSafeInteger(e.target.valueAsNumber) && e.target.valueAsNumber > 0)) updateConfig({ memory_scheduler: { ...scheduler, [key]: e.target.valueAsNumber } }); }} /></SettingsFieldHelp></label>)}</div></div>
      <ActivationMemorySettings scheduler={scheduler} />
      <label className="flex gap-2"><SettingsFieldHelp helpId="MemorySettings:5"><input type="checkbox" checked={config.memory_cross_session ?? true} onChange={e => updateConfig({ memory_cross_session: e.target.checked })} /></SettingsFieldHelp>{translateCurrent("ui.text.d2d70e497e3c")}</label>
      <label className="flex gap-2"><SettingsFieldHelp helpId="MemorySettings:6"><input type="checkbox" checked={config.memory_source_preferences ?? false} onChange={e => updateConfig({ memory_source_preferences: e.target.checked })} /></SettingsFieldHelp>{translateCurrent("ui.text.b2ce1cfbd77f")}</label>
      <label className="flex gap-2"><SettingsFieldHelp helpId="MemorySettings:7"><input type="checkbox" checked={config.memory_preference_dedup ?? false} onChange={e => updateConfig({ memory_preference_dedup: e.target.checked })} /></SettingsFieldHelp>{translateCurrent("ui.text.d7e6a3743c42")}</label>
    </>}
    <details className="settings-advanced"><summary data-settings-section>{translateCurrent('settings.redesign.dependencies')}</summary><div className="settings-advanced-body"><MemosDependenciesSettings /></div></details>
    {pending && <div className="fixed inset-0 z-[1000] flex items-center justify-center bg-black/65 p-4 backdrop-blur-sm" role="dialog" aria-modal="true" onMouseDown={e => e.stopPropagation()} onClick={e => e.stopPropagation()}><div className="w-full max-w-lg rounded-2xl border p-6 shadow-2xl" onMouseDown={e => e.stopPropagation()} onClick={e => e.stopPropagation()} style={{ background: 'var(--color-bg)', borderColor: 'var(--color-border)' }}><h3 className="text-lg font-semibold">{translateCurrent("ui.text.7d0b7f33336b")}<SettingsHelpIcon helpId="MemorySettings:section3" /></h3><p className="mt-2 text-sm" style={{ color: 'var(--color-text-secondary)' }}>{mode} → {pending}</p><label className="mt-5 flex items-start gap-3 rounded-lg p-3" style={{ background: 'var(--color-bg-secondary)' }}><SettingsFieldHelp helpId="MemorySettings:8"><input className="mt-1" type="checkbox" checked={migrate} disabled={busy} onChange={e => setMigrate(e.target.checked)} /></SettingsFieldHelp><span><strong>{translateCurrent("ui.text.118a7b8c4655")}</strong><span className="mt-1 block text-xs">{translateCurrent("ui.text.9a2ad2a1f2ab")}</span></span></label>{progress !== 'idle' && <p className="mt-4 text-sm" role={progress === 'error' ? 'alert' : 'status'} aria-live="polite">{message}{busy ? translateCurrent("ui.text.9fff15d37401") : ''}</p>}<div className="mt-6 flex justify-end gap-3"><button className="theme-button" disabled={busy} onClick={close}>{progress === 'done' || progress === 'error' ? translateCurrent("ui.text.3fd47edce45b") : translateCurrent("ui.text.2cd0f3be8738")}</button>{progress !== 'done' && <SettingsFieldHelp helpId="MemorySettings:action1" choice><button className="theme-button" disabled={busy} onClick={confirm}>{busy ? translateCurrent("ui.text.d3d21191f32e") : translateCurrent("ui.text.4ed43b57ba91")}</button></SettingsFieldHelp>}</div></div></div>}
    <details className="settings-advanced"><summary data-settings-section>{translateCurrent('settings.redesign.memoryRecords')}</summary><div className="settings-advanced-body"><MemoryRecords /></div></details>
    <details className="settings-advanced"><summary data-settings-section>{translateCurrent('settings.redesign.diagnostics')}</summary><div className="settings-advanced-body">    <section className="space-y-3 rounded-xl border p-4" style={{ borderColor: 'var(--color-border)' }}>
      <h3 className="font-medium">{translateCurrent('settings.redesign.memoryMaintenance')}</h3>
      <div className="flex flex-wrap gap-3"><button type="button" className="theme-button" onClick={() => void rebuildIndex()}>{translateCurrent('settings.redesign.rebuildIndex')}</button><button type="button" className="theme-button" onClick={() => void refreshDream()}>{translateCurrent('settings.redesign.refreshDream')}</button></div>
      {indexMessage && <p className="text-xs" role="status">{indexMessage}</p>}
      {dreamEvents.length > 0 && <div className="max-h-40 overflow-auto text-xs">{dreamEvents.map(([id, event]) => <pre key={id}>{JSON.stringify(event)}</pre>)}</div>}
    </section><MemoryEventLog /></div></details>
  </section>;
}

