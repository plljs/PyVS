import { translateCurrent, localizedLabels, useI18n as useLocaleRefresh } from "../../i18n";
import { SettingsFieldHelp, SettingsHelpIcon } from './SettingsFieldHelp';
import { useEffect, useState } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { useConfigStore, type MemosLocalServicesSettings } from '../../stores/useConfigStore';
import { defaultMemosLocalServices, toggleMemosDependency } from '../../services/memosLocalServices';
import { formatInvokeError } from '../../utils/errors';

type Status = { phase:string; error?:string|null; restart_required:boolean; dependencies:{name:string;path:string;available:boolean;running:boolean}[] };
const dependencies: {name:keyof MemosLocalServicesSettings; label:string; description:string}[] = localizedLabels([
  {name:'erlang',label:'Erlang',description:"ui.text.60774fbad0ea"},
  {name:'java',label:'Java',description:"ui.text.7c87c50eabf9"},
  {name:'neo4j',label:'Neo4j',description:"ui.text.a7e3f246d191"},
  {name:'postgres',label:'PostgreSQL',description:"ui.text.211730758c0a"},
  {name:'qdrant',label:'Qdrant',description:"ui.text.abe8d5cc2a66"},
  {name:'rabbitmq',label:'RabbitMQ',description:"ui.text.2a2ad25d2ecf"},
  {name:'redis',label:'Redis',description:"ui.text.8f9677210f3e"},
]);

export function MemosDependenciesSettings() {
  useLocaleRefresh();
  const config = useConfigStore(state => state.config);
  const [status, setStatus] = useState<Status | null>(null);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState('');
  const [saved, setSaved] = useState(false);
  const [revision, setRevision] = useState(0);
  useEffect(() => {
    let alive = true;
    let timer: ReturnType<typeof setTimeout> | undefined;
    async function refresh() {
      try {
        const result = await invoke<Status>('get_memos_local_services_status');
        if (!alive) return;
        setStatus(result);
        if (result.phase === 'starting') timer = setTimeout(() => void refresh(), 1500);
      } catch (failure) { if (alive) setError(formatInvokeError(failure)); }
    }
    void refresh();
    return () => { alive = false; if (timer) clearTimeout(timer); };
  }, [revision, config?.memory_mode]);
  const settings = { ...defaultMemosLocalServices, ...config?.memory_local_services };
  async function toggle(name: keyof MemosLocalServicesSettings, enabled: boolean) {
    if (saving) return;
    setSaving(true); setError('');
    try {
      await useConfigStore.getState().saveConfigPatch({ memory_local_services:toggleMemosDependency(settings,name,enabled) });
      setSaved(true); setRevision(previous => previous + 1);
    } catch (failure) { setError(formatInvokeError(failure)); }
    finally { setSaving(false); }
  }
  return <section className="space-y-3 rounded-xl border p-4" style={{borderColor:'var(--color-border)'}}>
    <div className="flex items-center justify-between gap-3"><h3 className="font-medium">{translateCurrent("ui.text.91ab3b1d038d")}<SettingsHelpIcon helpId="MemosDependenciesSettings:section0" /></h3><SettingsFieldHelp helpId="MemosDependenciesSettings:action0" choice><button type="button" className="theme-button text-sm" disabled={saving} onClick={() => setRevision(previous => previous + 1)}>{translateCurrent("ui.text.7f47116a73fd")}</button></SettingsFieldHelp></div>
    <p className="text-sm" style={{color:'var(--color-text-secondary)'}}>{translateCurrent("ui.text.ca525d2e229c")}</p>
    <p className="text-xs" style={{color:'var(--color-text-secondary)'}}>{translateCurrent("ui.text.88235f4976bd")}</p>
    <fieldset disabled={saving} className="min-w-0 space-y-2" aria-busy={saving}>
      {dependencies.map(dependency => {
        const info = status?.dependencies.find(item => item.name === dependency.name);
        return <label key={dependency.name} className="flex items-start gap-3 rounded-lg p-3" style={{background:'var(--color-bg-secondary)'}}>
          <SettingsFieldHelp helpId="MemosDependenciesSettings:0" title={dependency.label} description={dependency.description}><input type="checkbox" className="mt-1" aria-label={translateCurrent("ui.text.2a670fa94799", { p0: dependency.label })} checked={settings[dependency.name]} onChange={event => void toggle(dependency.name,event.target.checked)} /></SettingsFieldHelp>
          <span className="min-w-0 flex-1"><span className="font-medium">{dependency.label}</span>
            <span className="ml-2 text-xs" style={{color:'var(--color-text-secondary)'}}>{info?.running ? translateCurrent("ui.text.1f0eb99b7ed0") : status?.phase === 'starting' ? translateCurrent("ui.text.a5af78ebc816") : translateCurrent("ui.text.62cdc8713bcf")}{info && !info.available ? translateCurrent("ui.text.a8423f1f3b5c") : ''}</span>
            <span className="mt-1 block text-sm" style={{color:'var(--color-text-secondary)'}}>{dependency.description}</span>
            {info?.path && <span className="mt-1 block break-all font-mono text-xs" style={{color:'var(--color-text-secondary)'}}>{info.path}</span>}
          </span>
        </label>;
      })}
    </fieldset>
    {(saved || status?.restart_required) && <p role="status" className="text-sm">{translateCurrent("ui.text.ba0398aa4565")}</p>}
    {(error || status?.error) && <p role="alert" className="break-words text-sm" style={{color:'var(--color-danger)'}}>{error || status?.error}</p>}
  </section>;
}
