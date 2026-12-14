import { useI18n as useLocaleRefresh } from "../../i18n";
import { SettingsFieldHelp, SettingsHelpIcon } from './SettingsFieldHelp';
import { useSessionStore } from '../../stores/useSessionStore';
import { applyPermissionPreset } from '../../services/permissionPresets';
import { PermissionPresetManager } from './PermissionPresetManager';
import { HelpTip } from './HelpTip';
import { TerminalRulesByProject } from './TerminalRulesByProject';
import { useEffect, useRef, useState } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { ShieldCheck } from 'lucide-react';
import { useConfigStore } from '../../stores/useConfigStore';
import { useUIStore } from '../../stores/useUIStore';
import { useI18n } from '../../i18n';
import { formatInvokeError } from '../../utils/errors';

export function PermissionsSettings() {
  useLocaleRefresh();
  const { config } = useConfigStore();
  const sessionId = useSessionStore(state => state.currentSession?.id);
  const loadRevision = useRef(0);
  const { addToast } = useUIStore();
  const { t } = useI18n();
  const [activePreset, setActivePreset] = useState<string | null>(null);
  const [loading, setLoading] = useState(true);
  const [saving, setSaving] = useState(false);
  const [timeoutSecs, setTimeoutSecs] = useState<number | null>(null);

  // 预设与规则都保存为个人默认（全局），与当前工作区无关；这里只读取全局默认档位。
  const loadPreset = async () => {
    const revision = ++loadRevision.current;
    setLoading(true);
    try {
      const preset = await invoke<string | null>('get_global_permission_preset');
      if (revision !== loadRevision.current) return;
      setActivePreset(preset);
    } catch (error) {
      if (revision === loadRevision.current) addToast({ type: 'error', message: t('gui.permissionsLoadFailed', { error: formatInvokeError(error) }) });
    } finally {
      if (revision === loadRevision.current) setLoading(false);
    }
  };

  useEffect(() => {
    void loadPreset();
    return () => { ++loadRevision.current; };
  }, []);

  useEffect(() => {
    const configured = config?.permission_response_timeout_secs;
    setTimeoutSecs(configured == null ? null : Math.max(1, Math.min(86400, configured)));
  }, [config?.permission_response_timeout_secs]);

  const applyPreset = async (preset: string) => {
    if (saving) return;
    setSaving(true);
    try {
      // 不传工作区：档位写在个人默认里，对所有项目生效。
      await applyPermissionPreset(preset, sessionId);
      await loadPreset();
      window.dispatchEvent(new CustomEvent('permission-presets-updated'));
      addToast({ type: 'success', message: t('settings.configSaved') });
    } catch (error) { addToast({ type: 'error', message: formatInvokeError(error) }); }
    finally { setSaving(false); }
  };

  const busy = saving || loading;

  return (
    <div className="space-y-6 min-w-0">
      <div className="flex items-center justify-between gap-3">
        <h3 className="flex items-center gap-2 text-lg font-semibold" style={{ color: 'var(--color-text-primary)' }}>
          <ShieldCheck className="w-5 h-5" />
          {t('permission.strategyTitle')}
          <SettingsHelpIcon helpId="PermissionsSettings:section0" />
        </h3>
      </div>

      <section className="space-y-3 rounded-lg border p-3" style={{ borderColor: 'var(--color-border)' }}>
        <h4 className="font-medium">{t('permission.presetsTitle')}<SettingsHelpIcon helpId="PermissionsSettings:section1" /></h4>
        <PermissionPresetManager
          activePreset={activePreset}
          disabled={busy}
          onApply={applyPreset}
          onSaved={() => { void loadPreset(); window.dispatchEvent(new CustomEvent('permission-presets-updated')); }}
        />
      </section>

      <section className="flex items-center justify-between gap-3 rounded-lg border px-3 py-3" style={{ borderColor: 'var(--color-border)' }}>
        <div className="flex items-center gap-1 text-sm font-medium" style={{ color: 'var(--color-text-primary)' }}>
          {t('permission.responseTimeout')}
          <HelpTip>{t('permission.responseTimeoutDescription')}</HelpTip>
        </div>
        <div className="flex items-center gap-2 text-sm">
          <label className="flex items-center gap-1">
            <input
              type="checkbox"
              checked={timeoutSecs == null}
              onChange={(event) => {
                const value = event.target.checked ? null : 300;
                setTimeoutSecs(value);
                useConfigStore.getState().updateConfig({ permission_response_timeout_secs: value });
              }}
            />
            <span style={{ color: 'var(--color-text-secondary)' }}>{t('permission.noTimeout')}</span>
          </label>
          <SettingsFieldHelp helpId="PermissionsSettings:0"><input
            type="number"
            min={1}
            max={86400}
            step={1}
            disabled={timeoutSecs == null}
            value={timeoutSecs ?? ''}
            placeholder={t('permission.noTimeoutPlaceholder')}
            onChange={(event) => {
              // An empty box means "no limit"; never coerce it to 1 second.
              if (event.target.value === '') { setTimeoutSecs(null); useConfigStore.getState().updateConfig({ permission_response_timeout_secs: null }); return; }
              const value = Math.max(1, Math.min(86400, Math.trunc(Number(event.target.value)) || 1));
              setTimeoutSecs(value);
              useConfigStore.getState().updateConfig({ permission_response_timeout_secs: value });
            }}
            className="w-24 rounded border px-2 py-1 bg-transparent disabled:opacity-50"
            style={{ borderColor: 'var(--color-border)', color: 'var(--color-text-primary)' }}
          /></SettingsFieldHelp>
          <span style={{ color: 'var(--color-text-secondary)' }}>{t('permission.seconds')}</span>
        </div>
      </section>


      <TerminalRulesByProject />
    </div>
  );
}
