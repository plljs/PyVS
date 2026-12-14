import { registerSettingsEditor } from './settingsDrafts';
import { translateCurrent, useI18n as useLocaleRefresh } from "../../i18n";
import { SettingsFieldHelp, SettingsHelpIcon } from './SettingsFieldHelp';
import { useEffect, useMemo, useState } from 'react';
import {
  ChevronDown,
  ChevronRight,
  FileLock2,
  Loader2,
  Network,
  RotateCcw,
  Save,
  ShieldCheck,
  SlidersHorizontal,
  TerminalSquare,
} from 'lucide-react';
import { useConfigStore } from '../../stores/useConfigStore';
import { useUIStore } from '../../stores/useUIStore';
import { useI18n, translate } from '../../i18n';
import { formatInvokeError } from '../../utils/errors';

type JsonObject = Record<string, unknown>;

export function SecuritySettings() {
  useLocaleRefresh();
  const { config, updateConfig, settingsWorkspace } = useConfigStore();
  const { addToast } = useUIStore();
  const { t } = useI18n();
  const [sandbox, setSandbox] = useState<JsonObject>({});
  const [sandboxJson, setSandboxJson] = useState('{}');
  const [sandboxLoading, setSandboxLoading] = useState(true);
  const [sandboxSaving, setSandboxSaving] = useState(false);
  const [advancedOpen, setAdvancedOpen] = useState(false);
  const [jsonError, setJsonError] = useState<string | null>(null);

  const loadSandboxSettings = async () => {
    const value = useConfigStore.getState().config?.sandbox || { enabled: true };
    setSandbox(value); setSandboxJson(JSON.stringify(value, null, 2)); setJsonError(null); setSandboxLoading(false);
  };
  useEffect(() => { void loadSandboxSettings(); }, [settingsWorkspace, config?.sandbox]);

  const applyLoadedSandbox = (value: JsonObject) => {
    setSandbox(value);
    setSandboxJson(JSON.stringify(value, null, 2));
    setJsonError(null);
    updateConfig({ sandbox: value });
  };


  const updateSecurity = (updates: Partial<SecuritySettingsValue>) => {
    updateConfig(updates);

  };
  const updateSandbox = (updater: (draft: JsonObject) => void) => {
    const next = structuredClone(useConfigStore.getState().config?.sandbox || sandbox);
    delete next.permissionPreset;
    updater(next);
    setSandbox(next);
    setSandboxJson(JSON.stringify(next, null, 2));
    setJsonError(null);
    updateConfig({ sandbox: next });

  };

  const setRootBoolean = (key: string, value: boolean) => {
    updateSandbox((draft) => {
      draft[key] = value;
      if (key === 'enabled' && value) { draft.failIfUnavailable = true; draft.allowUnsandboxedCommands = false; }
      if (key === 'enabled' && !value) draft.failIfUnavailable = false;
      if (key === 'allowUnsandboxedCommands' && value) draft.failIfUnavailable = false;
      if (key === 'failIfUnavailable' && value) { draft.enabled = true; draft.allowUnsandboxedCommands = false; }
    });
  };

  const setNestedValue = (section: string, key: string, value: unknown) => {
    updateSandbox((draft) => {
      const nested = asObject(draft[section]);
      nested[key] = value;
      draft[section] = nested;
    });
  };

  const saveAllSettings = async () => {
    setSandboxSaving(true);
    try {
      const value = advancedOpen ? parseSandboxJson(sandboxJson) : sandbox;
      // 统一保存所有设置：attachment_access_restricted + sandbox
      // 使用 saveConfig 确保所有字段一起持久化，避免部分丢失
      const latestConfig = useConfigStore.getState().config;
      if (!latestConfig) return;

      // Workspace settings override global settings at runtime. Persist to
      // the active workspace when one exists, otherwise the change can look
      // saved in the UI but be immediately shadowed by .poem/settings.json.
      await useConfigStore.getState().saveConfigPatch({ attachment_access_restricted: latestConfig.attachment_access_restricted, sandbox: value });

      // 更新本地状态
      applyLoadedSandbox(value);
      addToast({ type: 'success', message: t('gui.securitySaved') });
    } catch (error) {
      const message = formatInvokeError(error);
      setJsonError(message);
      addToast({ type: 'error', message: t('gui.securitySaveFailed', { error: message }) });
    } finally {
      setSandboxSaving(false);
    }
  };

  const resetSandboxSettings = async () => {
    setSandboxSaving(true);
    try {
      // Reset restores the shared secure default; disabling is a separate switch.
      const resetValue = { enabled: true } as JsonObject;
      const latestConfig = useConfigStore.getState().config;
      if (latestConfig) {
        await useConfigStore.getState().saveConfigPatch({ sandbox: resetValue });
      }
      applyLoadedSandbox(resetValue);
      addToast({ type: 'success', message: t('gui.sandboxReset') });
    } catch (error) {
      addToast({ type: 'error', message: t('gui.sandboxResetFailed', { error: formatInvokeError(error) }) });
    } finally {
      setSandboxSaving(false);
    }
  };

  const syncJsonToVisual = () => {
    try {
      applyLoadedSandbox(parseSandboxJson(sandboxJson));
      addToast({ type: 'success', message: t('gui.advancedJsonSynced') });
    } catch (error) {
      setJsonError(formatInvokeError(error));
    }
  };

  const updateSandboxJson = (value: string) => {
    setSandboxJson(value);
    try {
      const parsed = parseSandboxJson(value);
      setSandbox(parsed);
      updateConfig({ sandbox: parsed });
      setJsonError(null);
    } catch (error) {
      setJsonError(formatInvokeError(error));
    }
  };

  useEffect(() => registerSettingsEditor('sandbox-json', {
    dirty: advancedOpen && (Boolean(jsonError) || sandboxJson !== JSON.stringify(config?.sandbox || {enabled:true}, null, 2)),
    validate: () => { if (advancedOpen) parseSandboxJson(sandboxJson); },
    save: async () => { if (advancedOpen) updateConfig({sandbox:parseSandboxJson(sandboxJson)}); },
    discard: () => { void loadSandboxSettings(); },
  }), [advancedOpen, sandboxJson, config?.sandbox, jsonError]);

  const network = useMemo(() => asObject(sandbox.network), [sandbox]);
  const filesystem = useMemo(() => asObject(sandbox.filesystem), [sandbox]);

  return (
    <div className="space-y-6">
      <h3 className="text-lg font-semibold" style={{ color: 'var(--color-text-primary)' }}>{t('security.title')}<SettingsHelpIcon helpId="SecuritySettings:section0" /></h3>

      <div className="p-4 rounded-lg" style={{ backgroundColor: 'var(--color-bg-main)' }}>
        <div className="flex items-center justify-between gap-4">
          <div className="flex items-start gap-3">
            <SlidersHorizontal className="mt-0.5 h-5 w-5" style={{ color: 'var(--color-skill)' }} />
            <div>
              <span className="font-medium text-sm" style={{ color: 'var(--color-text-primary)' }}>{t('security.fileAccess')}</span>
              <p className="mt-1 text-xs" style={{ color: 'var(--color-text-secondary)' }}>{t('security.fileAccessHelp')}</p>
            </div>
          </div>
          <Toggle helpTitle={t('security.fileAccess')} helpDescription={t('security.fileAccessHelp')} checked={Boolean(config?.attachment_access_restricted)} onChange={(checked) => updateSecurity({ attachment_access_restricted: checked })} />
        </div>
      </div>

      <p className="text-xs opacity-75">{t('security.runtimeSupport')}</p>
      {config?.runtime_capabilities && <p className="text-xs" role="status">{t('security.runtimeStatus', {
        enabled: t(config.runtime_capabilities.sandboxEnabled ? 'security.stateEnabled' : 'security.stateDisabled'),
        backend: config.runtime_capabilities.sandboxSelectedBackend || t('security.backendUnavailable'),
        isolation: t(config.runtime_capabilities.sandboxDegraded ? 'security.isolationDegraded' : 'security.isolationEnforced'),
      })}</p>}
      {(config?.runtime_diagnostics || []).map((message, index) => <p key={index} className="text-xs text-amber-600" role="alert">{message}</p>)}
      <section className="space-y-4">
        <div className="flex items-center justify-between gap-3">
          <div>
            <h4 className="text-sm font-semibold" style={{ color: 'var(--color-text-primary)' }}>{t('security.sandboxTitle')}<SettingsHelpIcon helpId="SecuritySettings:section1" /></h4>
            <p className="mt-1 text-xs" style={{ color: 'var(--color-text-secondary)' }}>
              {t('security.sandboxHelp')}
            </p>
          </div>
          <div className="flex items-center gap-2">
            <SettingsFieldHelp helpId="SecuritySettings:action0" choice><button type="button" onClick={resetSandboxSettings} disabled={sandboxLoading || sandboxSaving} className="inline-flex items-center gap-2 rounded-md px-3 py-2 text-sm disabled:opacity-50 themed-btn-secondary">
              <RotateCcw className="h-4 w-4" />{t('security.reset')}
            </button></SettingsFieldHelp>
            <SettingsFieldHelp helpId="SecuritySettings:action1" choice><button type="button" onClick={saveAllSettings} disabled={sandboxLoading || sandboxSaving || Boolean(jsonError)} className="inline-flex items-center gap-2 rounded-md px-3 py-2 text-sm disabled:opacity-50 themed-btn-primary">
              {sandboxSaving ? <Loader2 className="h-4 w-4 animate-spin" /> : <Save className="h-4 w-4" />}{t('security.save')}
            </button></SettingsFieldHelp>
          </div>
        </div>

        {sandboxLoading ? (
          <div className="flex h-40 items-center justify-center"><Loader2 className="h-6 w-6 animate-spin" /></div>
        ) : (
          <>
            <p className="text-xs leading-5" style={{ color: 'var(--color-text-secondary)' }}>
               {translateCurrent("ui.text.83627418a8e8")} </p>
            <SettingsSection icon={<ShieldCheck className="h-5 w-5" />} title={t('security.basicIsolationTitle')} description={t('security.basicIsolationDesc')}>
              <SwitchRow label={t('security.enableSandbox')} description={t('security.enableSandboxDesc')} checked={sandbox.enabled !== false} onChange={(value) => setRootBoolean('enabled', value)} />
              <SwitchRow label={t('security.failIfUnavailable')} description={t('security.failIfUnavailableDesc')} checked={sandbox.failIfUnavailable === true || (sandbox.failIfUnavailable == null && sandbox.enabled !== false && sandbox.allowUnsandboxedCommands !== true)} onChange={(value) => setRootBoolean('failIfUnavailable', value)} />
              <SwitchRow label={t('security.allowUnsandboxed')} description={t('security.allowUnsandboxedDesc')} checked={bool(sandbox.allowUnsandboxedCommands)} onChange={(value) => setRootBoolean('allowUnsandboxedCommands', value)} danger />
            </SettingsSection>

            <SettingsSection icon={<Network className="h-5 w-5" />} title={t('security.networkAccessTitle')} description={t('security.networkAccessDesc')}>
              <ListField label={t('security.allowedDomains')} description={t('security.allowedDomainsDesc')} value={stringList(network.allowedDomains)} placeholder={t('security.allowedDomainsPlaceholder')} onChange={(value) => setNestedValue('network', 'allowedDomains', value)} />
              <p className="text-xs themed-text-secondary">{t('security.allowedDomainsCapabilityNotice')}</p>
              <ListField disabled label={t('security.allowedUnixSockets')} description={t('security.allowedUnixSocketsDesc')} value={stringList(network.allowUnixSockets)} placeholder={t('security.unixSocketPlaceholder')} onChange={(value) => setNestedValue('network', 'allowUnixSockets', value)} />
              <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
                <NumberField label={t('security.httpProxyPort')} value={optionalNumber(network.httpProxyPort)} onChange={(value) => setNestedValue('network', 'httpProxyPort', value)} />
                <NumberField disabled label={t('security.socksProxyPort')} value={optionalNumber(network.socksProxyPort)} onChange={(value) => setNestedValue('network', 'socksProxyPort', value)} />
              </div>
            </SettingsSection>

            <SettingsSection icon={<FileLock2 className="h-5 w-5" />} title={t('security.filesystemTitle')} description={t('security.filesystemDesc')}>
              <div className="grid grid-cols-1 gap-4 lg:grid-cols-2">
                <ListField label={t('security.allowWrite')} value={stringList(filesystem.allowWrite)} placeholder={t('security.allowWritePlaceholder')} onChange={(value) => setNestedValue('filesystem', 'allowWrite', value)} />
                <ListField label={t('security.denyWrite')} value={stringList(filesystem.denyWrite)} placeholder={t('security.denyWritePlaceholder')} onChange={(value) => setNestedValue('filesystem', 'denyWrite', value)} />
                <ListField label={t('security.allowRead')} value={stringList(filesystem.allowRead)} placeholder={t('security.allowReadPlaceholder')} onChange={(value) => setNestedValue('filesystem', 'allowRead', value)} />
                <ListField label={t('security.denyRead')} value={stringList(filesystem.denyRead)} placeholder={t('security.denyReadPlaceholder')} onChange={(value) => setNestedValue('filesystem', 'denyRead', value)} />
              </div>
              <p className="text-xs themed-text-secondary">{t('security.denyPolicyNotice')}</p>
            </SettingsSection>

            <SettingsSection icon={<TerminalSquare className="h-5 w-5" />} title={t('security.commandExceptionsTitle')} description={t('security.commandExceptionsDesc')}>
              <ListField label={t('security.excludedCommands')} value={stringList(sandbox.excludedCommands)} placeholder={t('security.excludedCommandsPlaceholder')} onChange={(value) => updateSandbox((draft) => { draft.excludedCommands = value; })} />
            </SettingsSection>

            <div className="rounded-lg border" style={{ borderColor: 'var(--color-border)', backgroundColor: 'var(--color-bg-main)' }}>
              <SettingsFieldHelp helpId="SecuritySettings:action2" choice><button type="button" onClick={() => setAdvancedOpen((open) => !open)} className="flex w-full items-center gap-2 px-4 py-3 text-left text-sm font-medium" style={{ color: 'var(--color-text-primary)' }}>
                {advancedOpen ? <ChevronDown className="h-4 w-4" /> : <ChevronRight className="h-4 w-4" />}
                {t('security.advancedJson')}
              </button></SettingsFieldHelp>
              {advancedOpen && (
                <div className="space-y-3 border-t p-4" style={{ borderColor: 'var(--color-border)' }}>
                  <p className="text-xs" style={{ color: 'var(--color-text-secondary)' }}>{t('security.advancedJsonHelp')}</p>
                  <SettingsFieldHelp helpId="SecuritySettings:0"><textarea value={sandboxJson} onChange={(event) => updateSandboxJson(event.target.value)} spellCheck={false} className="h-72 w-full resize-y rounded-md px-3 py-2 font-mono text-xs outline-none themed-input" style={{ color: 'var(--color-text-primary)' }} /></SettingsFieldHelp>
                  {jsonError && <p className="text-xs text-red-500">{jsonError}</p>}
                  <SettingsFieldHelp helpId="SecuritySettings:action3" choice><button type="button" onClick={syncJsonToVisual} disabled={Boolean(jsonError)} className="rounded-md px-3 py-2 text-sm disabled:opacity-50 themed-btn-secondary">{t('security.syncToVisual')}</button></SettingsFieldHelp>
                </div>
              )}
            </div>
          </>
        )}
      </section>
    </div>
  );
}

function SettingsSection({ icon, title, description, children }: { icon: React.ReactNode; title: string; description: string; children: React.ReactNode }) {
  useLocaleRefresh();
  return <div className="rounded-lg border p-4" style={{ borderColor: 'var(--color-border)', backgroundColor: 'var(--color-bg-main)' }}>
    <div className="mb-4 flex items-start gap-3"><span style={{ color: 'var(--color-skill)' }}>{icon}</span><div><h5 className="text-sm font-semibold" style={{ color: 'var(--color-text-primary)' }}>{title}<SettingsHelpIcon helpId="SecuritySettings:group" title={title} description={description} /></h5><p className="mt-1 text-xs" style={{ color: 'var(--color-text-secondary)' }}>{description}</p></div></div>
    <div className="space-y-4">{children}</div>
  </div>;
}

function SwitchRow({ label, description, checked, onChange, danger = false }: { label: string; description?: string; checked: boolean; onChange: (checked: boolean) => void; danger?: boolean }) {
  useLocaleRefresh();
  return <div className="flex items-center justify-between gap-4"><div><p className="text-sm font-medium" style={{ color: danger ? 'var(--color-warning)' : 'var(--color-text-primary)' }}>{label}</p>{description && <p className="mt-1 text-xs" style={{ color: 'var(--color-text-secondary)' }}>{description}</p>}</div><Toggle checked={checked} onChange={onChange} helpTitle={label} helpDescription={description} /></div>;
}

function Toggle({ checked, onChange, helpTitle, helpDescription }: { checked: boolean; onChange: (checked: boolean) => void; helpTitle: string; helpDescription?: string }) {
  useLocaleRefresh();
  return <SettingsFieldHelp helpId="SecuritySettings:1" title={helpTitle} description={helpDescription}><label className="relative inline-flex shrink-0 cursor-pointer items-center"><input type="checkbox" checked={checked} onChange={(event) => onChange(event.target.checked)} className="peer sr-only" /><div className="h-6 w-11 rounded-full bg-gray-300 after:absolute after:left-[2px] after:top-[2px] after:h-5 after:w-5 after:rounded-full after:bg-white after:transition-all after:content-[''] peer-checked:bg-indigo-500 peer-checked:after:translate-x-full" /></label></SettingsFieldHelp>;
}

function ListField({ label, description, value, placeholder, onChange, disabled = false }: { label: string; description?: string; value: string[]; placeholder?: string; onChange: (value: string[]) => void; disabled?: boolean }) {
  useLocaleRefresh();
  return <label className="block"><span className="text-sm font-medium" style={{ color: 'var(--color-text-primary)' }}>{label}</span>{description && <span className="mt-1 block text-xs" style={{ color: 'var(--color-text-secondary)' }}>{description}</span>}<SettingsFieldHelp helpId="SecuritySettings:2" title={label} description={description}><textarea disabled={disabled} value={value.join('\n')} placeholder={placeholder} onChange={(event) => onChange(lines(event.target.value))} spellCheck={false} className="mt-2 h-24 w-full resize-y rounded-md px-3 py-2 font-mono text-xs outline-none themed-input" /></SettingsFieldHelp></label>;
}

function NumberField({ label, value, onChange, disabled = false }: { label: string; value?: number; onChange: (value: number | undefined) => void; disabled?: boolean }) {
  useLocaleRefresh();
  return <label className="block"><span className="text-sm font-medium" style={{ color: 'var(--color-text-primary)' }}>{label}</span><SettingsFieldHelp helpId="SecuritySettings:3" title={label}><input disabled={disabled} type="number" min={0} max={65535} value={value ?? ''} onChange={(event) => onChange(event.target.value === '' ? undefined : Number(event.target.value))} className="mt-2 w-full rounded-md px-3 py-2 text-sm outline-none themed-input" /></SettingsFieldHelp></label>;
}

function parseSandboxJson(source: string): JsonObject {
  const value = JSON.parse(source);
  if (!value || Array.isArray(value) || typeof value !== 'object') throw new Error(translate(useConfigStore.getState().config?.language, 'security.sandboxMustBeObject'));
  return value as JsonObject;
}

function asObject(value: unknown): JsonObject { return value && !Array.isArray(value) && typeof value === 'object' ? { ...(value as JsonObject) } : {}; }
function bool(value: unknown): boolean { return value === true; }
function optionalNumber(value: unknown): number | undefined { return typeof value === 'number' && Number.isFinite(value) ? value : undefined; }
function stringList(value: unknown): string[] { return Array.isArray(value) ? value.filter((item): item is string => typeof item === 'string') : []; }
function lines(value: string): string[] { return Array.from(new Set(value.split(/\r?\n/).map((item) => item.trim()).filter(Boolean))); }

interface SecuritySettingsValue { attachment_access_restricted: boolean; }
