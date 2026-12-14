import { registerSettingsEditor } from './settingsDrafts';
import { formatInvokeError } from '../../utils/errors';
import { translateCurrent, useI18n as useLocaleRefresh } from "../../i18n";
import { SettingsFieldHelp, SettingsHelpIcon } from './SettingsFieldHelp';
import { useEffect, useState } from 'react';
import { useConfigStore, type AppConfig } from '../../stores/useConfigStore';

type Scheduler = NonNullable<AppConfig['memory_scheduler']>;
export function ActivationMemorySettings({ scheduler }: { scheduler: Scheduler }) {
  useLocaleRefresh();
  const [interval, setInterval] = useState(String(scheduler.activation_interval ?? 300));
  const [capacity, setCapacity] = useState(String(scheduler.activation_capacity ?? 20));
  const [error, setError] = useState('');
  const [saved, setSaved] = useState(false);
  const [busy, setBusy] = useState(false);
  useEffect(() => { setInterval(String(scheduler.activation_interval ?? 300)); setCapacity(String(scheduler.activation_capacity ?? 20)); setSaved(false); }, [scheduler.activation_interval, scheduler.activation_capacity]);
  const stage = (patch: Partial<Scheduler>) => {
    const current = useConfigStore.getState().config?.memory_scheduler || scheduler;
    useConfigStore.getState().updateConfig({memory_scheduler:{...current,...patch,...(!current.activation ? {activation:{backend:'local_activation',config:{}}} : {})}});
  };
  const save = async (remove = false) => {
    setError(''); setSaved(false); setBusy(true);
    try {
      if (remove) {
        useConfigStore.getState().updateConfig({memory_scheduler:{activation:null}});
      } else {
        const seconds = Number(interval);
        const limit = Number(capacity);
        if (!interval.trim() || !Number.isFinite(seconds) || seconds < 0) throw new Error(translateCurrent("ui.text.d15d34a343f7"));
        if (!capacity.trim() || !Number.isSafeInteger(limit) || limit <= 0) throw new Error(translateCurrent("ui.text.f5f51c5df75d"));
        useConfigStore.getState().updateConfig({ memory_scheduler: {
          activation_interval: seconds, activation_capacity: limit,
          activation: { backend: 'local_activation', config: {} },
        } });
      }
      setSaved(true);
    } catch (reason) { setError(formatInvokeError(reason)); }
    finally { setBusy(false); }
  };
  useEffect(() => registerSettingsEditor('memory-activation', {
    dirty: interval !== String(scheduler.activation_interval ?? 300) || capacity !== String(scheduler.activation_capacity ?? 20),
    busy,
    validate: () => {
      if (!interval.trim() || !Number.isFinite(Number(interval)) || Number(interval) < 0) throw new Error(translateCurrent('ui.text.d15d34a343f7'));
      if (!capacity.trim() || !Number.isSafeInteger(Number(capacity)) || Number(capacity) <= 0) throw new Error(translateCurrent('ui.text.f5f51c5df75d'));
    },
    save: async () => { stage({activation_interval:Number(interval),activation_capacity:Number(capacity)}); },
    discard: () => { const value = useConfigStore.getState().config?.memory_scheduler; setInterval(String(value?.activation_interval ?? 300)); setCapacity(String(value?.activation_capacity ?? 20)); setError(''); },
  }), [interval, capacity, scheduler.activation_interval, scheduler.activation_capacity, scheduler.activation?.backend, busy]);
  return <div className="space-y-3 rounded-xl border p-4" style={{ borderColor: 'var(--color-border)' }}>
    <div className="flex items-center justify-between gap-3"><h3 className="font-medium">{translateCurrent("ui.text.53c739901e6a")}<SettingsHelpIcon helpId="ActivationMemorySettings:section0" /></h3><span className="text-xs" style={{ color: 'var(--color-text-secondary)' }}>{scheduler.activation?.backend === 'local_activation' ? translateCurrent("ui.text.e470150c1244") : scheduler.activation ? translateCurrent("ui.text.cc40b17ec287") : translateCurrent("ui.text.f95ea7f4c063")}</span></div>
    {scheduler.activation && scheduler.activation.backend !== 'local_activation' && <p className="text-sm" role="status">{translateCurrent("ui.text.9846a76a2c92")}</p>}
    <p className="text-sm" style={{ color: 'var(--color-text-secondary)' }}>{translateCurrent("ui.text.c11fb3702112")}</p>
    <label className="block text-sm">{translateCurrent("ui.text.5cf14716875d")}<SettingsFieldHelp helpId="ActivationMemorySettings:0"><input aria-label={translateCurrent("ui.text.e20afdd143cd")} type="number" min={0} step="any" className="theme-input mt-1 w-full" value={interval} onChange={e => { setInterval(e.target.value); setSaved(false); if (e.target.value !== '' && Number.isFinite(e.target.valueAsNumber) && e.target.valueAsNumber >= 0) stage({activation_interval:e.target.valueAsNumber}); }} /></SettingsFieldHelp></label>
    <label className="block text-sm">{translateCurrent("ui.text.105fc8e16e35")}<SettingsFieldHelp helpId="ActivationMemorySettings:1"><input aria-label={translateCurrent("ui.text.08c28a0e4a4c")} type="number" min={1} step={1} className="theme-input mt-1 w-full" value={capacity} onChange={e => { setCapacity(e.target.value); setSaved(false); if (Number.isSafeInteger(e.target.valueAsNumber) && e.target.valueAsNumber > 0) stage({activation_capacity:e.target.valueAsNumber}); }} /></SettingsFieldHelp></label>
    <p className="text-xs" style={{ color: 'var(--color-text-secondary)' }}>{translateCurrent("ui.text.43f1ddfc4ece")}</p>
    <div className="flex gap-3"><SettingsFieldHelp helpId="ActivationMemorySettings:action0" choice><button type="button" disabled={busy} className="theme-button" onClick={() => void save()}>{translateCurrent("ui.text.574926b888d3")}</button></SettingsFieldHelp><SettingsFieldHelp helpId="ActivationMemorySettings:action1" choice><button type="button" disabled={busy || !scheduler.activation} className="theme-button" onClick={() => void save(true)}>{translateCurrent("ui.text.9037562af36a")}</button></SettingsFieldHelp></div>
    {error && <p role="alert" className="text-sm" style={{ color: 'var(--color-error)' }}>{error}</p>}
    {saved && <p role="status" className="text-sm">{translateCurrent('settings.persistence.activationStaged')}</p>}
  </div>;
}
