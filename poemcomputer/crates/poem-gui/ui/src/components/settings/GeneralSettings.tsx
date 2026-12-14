import { translateCurrent, useI18n as useLocaleRefresh } from "../../i18n";
import { SettingsFieldHelp, SettingsHelpIcon } from './SettingsFieldHelp';
import { useEffect, useState } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { useConfigStore } from '../../stores/useConfigStore';
import { useUIStore } from '../../stores/useUIStore';
import { FolderOpen, Loader2 } from 'lucide-react';
import { cleanWorkspacePath } from '../../utils/path';
import { useI18n } from '../../i18n';
import { formatInvokeError } from '../../utils/errors';
import { WorkingDirectoryDialog } from '../common/WorkingDirectoryDialog';

export function GeneralSettings() {
  const settingsDiagnostics = useConfigStore(state => state.settingsDiagnostics);
  useLocaleRefresh();
  const { config, updateConfig, loadConfig, saveConfigPatch, settingsWorkspace } = useConfigStore();
  const { addToast } = useUIStore();
  const [defaultWorkDirectory, setDefaultWorkDirectory] = useState(config?.default_work_directory || '');
  const [showDefaultWorkDialog, setShowDefaultWorkDialog] = useState(false);
  const [savingDefaultWork, setSavingDefaultWork] = useState(false);
  useEffect(() => { setDefaultWorkDirectory(config?.default_work_directory || ''); }, [config?.default_work_directory]);
  const saveDefaultWorkDirectory = async (path = defaultWorkDirectory) => {
    setSavingDefaultWork(true);
    try {
      await saveConfigPatch({ default_work_directory: cleanWorkspacePath(path) });
      setShowDefaultWorkDialog(false);
      addToast({ type: 'success', message: translateCurrent("ui.text.e6c8e4c9a450") });
    } catch (error) {
      addToast({ type: 'error', message: formatInvokeError(error) });
    } finally { setSavingDefaultWork(false); }
  };
  const workspace = settingsWorkspace || config?.working_directory || null;
  const [selectingDir, setSelectingDir] = useState(false);
  const [cacheDirectory, setCacheDirectory] = useState(() => cleanWorkspacePath(config?.runtime_preferences?.cacheDirectory || ''));
  const [storageStatus,setStorageStatus]=useState<{cache_directory:string|null;entries:{category:string;source:string;actual:string|null;error:string|null}[]} | null>(null);
  const [storageError,setStorageError]=useState('');
  const [storageRefresh,setStorageRefresh]=useState(0);  const [runtimeEnvironments, setRuntimeEnvironments] = useState<{id:string;label:string;configuredPath:string|null;selectedPath:string|null;candidates:string[];searchOrder:string[];available:boolean}[]>([]);
  const [runtimeEnvironmentError, setRuntimeEnvironmentError] = useState('');
  const refreshRuntimeEnvironments = () => {
    invoke<{id:string;label:string;configuredPath:string|null;selectedPath:string|null;candidates:string[];searchOrder:string[];available:boolean}[]>('get_runtime_environment')
      .then(value => { setRuntimeEnvironments(value); setRuntimeEnvironmentError(''); })
      .catch(error => setRuntimeEnvironmentError(formatInvokeError(error)));
  };
  useEffect(() => { refreshRuntimeEnvironments(); }, [config?.runtime_preferences?.pythonPath, config?.runtime_preferences?.nodePath, config?.runtime_preferences?.gitDirectory]);
  useEffect(()=>{
    let disposed=false;
    invoke<{cache_directory:string|null;entries:{category:string;source:string;actual:string|null;error:string|null}[]}>('get_storage_status',{workspace}).then(status=>{
      if(disposed)return;setStorageStatus(status);setStorageError('');
      setCacheDirectory(cleanWorkspacePath(status.cache_directory || config?.runtime_preferences?.cacheDirectory || ''));
    }).catch(error=>{if(!disposed)setStorageError(formatInvokeError(error));});
    return()=>{disposed=true;};
  },[workspace,config?.runtime_preferences?.cacheDirectory,config?.runtime_preferences?.shellCacheDirectory,storageRefresh]);
  const [migratingCache, setMigratingCache] = useState(false);
  const migrateCache = async () => {
    setMigratingCache(true);
    try {
      await invoke('migrate_cache_directory', {path:cleanWorkspacePath(cacheDirectory.trim()),workspace});
      // The migration transaction already persists its canonical redirect and cache directory.
      await useConfigStore.getState().loadConfig();
      setStorageRefresh(value=>value+1);
      addToast({type:'success',message:translateCurrent("ui.text.5d67956543d8")});
    } catch (error) {addToast({type:'error',message:formatInvokeError(error)});}
    finally {setMigratingCache(false);}
  };
  const [showDirectoryDialog, setShowDirectoryDialog] = useState(false);
  const { t } = useI18n();
  const [changingStorage,setChangingStorage]=useState<{category:string;label:string;path:string}|null>(null);
  const changeStorageDirectory=async (path:string|null) => {
    if(!path || !changingStorage || migratingCache)return;
    setMigratingCache(true);
    try {
      await invoke('change_storage_directory',{category:changingStorage.category,path:cleanWorkspacePath(path),workspace});
      setChangingStorage(null);setStorageRefresh(value=>value+1);
      addToast({type:'success',message:t('settings.storage.changed')});
    }catch(error){addToast({type:'error',message:formatInvokeError(error)});}
    finally{setMigratingCache(false);}
  };


  const handleSelectDirectory = () => {
    setShowDirectoryDialog(true);
  };

  const handleConfirmDirectory = async (path: string | null) => {
    if (!path) return;
    const cleanPath = cleanWorkspacePath(path);
    setSelectingDir(true);
    try {
      await invoke('save_working_directory', { path: cleanPath });
      await loadConfig();
      addToast({
        type: 'success',
        message: t('settings.directorySelected', {
          path: cleanPath,
        }),
      });
      setShowDirectoryDialog(false);
    } catch (error) {
      console.error('Failed to select directory:', error);
      addToast({ type: 'error', message: t('settings.directorySelectFailed', { error: formatInvokeError(error) }) });
    } finally {
      setSelectingDir(false);
    }
  };


  return (
    <div className="space-y-6">
      {settingsDiagnostics.length > 0 && <section role="status" className="space-y-2 rounded-xl border border-amber-500/40 p-4 text-sm">
        <h3 className="font-medium">{t('settings.unknownKeys')}</h3>
        {settingsDiagnostics.map((message, index) => <p key={`${index}:${message}`} className="break-words text-xs themed-text-secondary">{message}</p>)}
      </section>}
      <section className="space-y-2">
        <h3 className="text-sm font-semibold">{t('settings.workingDirectory')}<SettingsHelpIcon helpId="GeneralSettings:section0" /></h3>
        <label htmlFor="default-work-directory" className="flex items-center gap-2 text-sm font-medium"><FolderOpen className="w-4 h-4" />{translateCurrent("ui.text.096dd5ee1fad")}</label>
        <div className="flex gap-2">
          <SettingsFieldHelp helpId="GeneralSettings:0"><input id="default-work-directory" className="flex-1 px-3 py-2 rounded-lg text-sm themed-input" value={defaultWorkDirectory} onChange={event => { setDefaultWorkDirectory(event.target.value); updateConfig({ default_work_directory: event.target.value }); }} placeholder="~/poemai/work" /></SettingsFieldHelp>
          <SettingsFieldHelp helpId="GeneralSettings:action0" choice><button type="button" className="px-3 py-2 rounded-lg text-sm themed-btn-primary" disabled={savingDefaultWork} onClick={() => setShowDefaultWorkDialog(true)}>{translateCurrent("ui.text.c11330b85234")}</button></SettingsFieldHelp>
          <SettingsFieldHelp helpId="GeneralSettings:action1" choice><button type="button" className="px-3 py-2 rounded-lg text-sm themed-btn-primary" disabled={savingDefaultWork} onClick={() => void saveDefaultWorkDirectory()}>{savingDefaultWork ? translateCurrent("ui.text.ff509c9ba052") : translateCurrent("ui.text.e22c00de42f6")}</button></SettingsFieldHelp>
        </div>
        <p className="text-xs text-[var(--color-text-secondary)]">{translateCurrent("ui.text.5b8ec1610da1")}</p>
      </section>
      {showDefaultWorkDialog && <WorkingDirectoryDialog title={translateCurrent("ui.text.096dd5ee1fad")} description={translateCurrent("ui.text.a11bff7b8314")} initialPath={defaultWorkDirectory} onConfirm={path => void saveDefaultWorkDirectory(path || '')} onCancel={() => setShowDefaultWorkDialog(false)} />}

      <div>
        <label className="flex items-center gap-2 text-sm font-medium mb-2" style={{ color: 'var(--color-text-primary)' }}>
          <FolderOpen className="w-4 h-4" />
          {t('settings.workingDirectory')}
        </label>
        <div className="flex gap-2">
          <SettingsFieldHelp helpId="GeneralSettings:1"><input
            type="text"
            value={cleanWorkspacePath(config?.working_directory || '')}
            onChange={(e) => updateConfig({ working_directory: cleanWorkspacePath(e.target.value) })}
            className="flex-1 px-3 py-2 rounded-lg text-sm outline-none themed-input"
            placeholder={t('settings.workingDirectoryPlaceholder')}
          /></SettingsFieldHelp>
          <SettingsFieldHelp helpId="GeneralSettings:action2" choice><button
            onClick={handleSelectDirectory}
            disabled={selectingDir}
            className="flex items-center gap-2 px-3 py-2 rounded-lg transition-smooth disabled:opacity-50 themed-btn-primary"
          >
            {selectingDir ? (
              <Loader2 className="w-4 h-4 animate-spin" />
            ) : (
              <FolderOpen className="w-4 h-4" />
            )}
            {selectingDir ? t('common.selecting') : t('common.select')}
          </button></SettingsFieldHelp>
        </div>
        <p className="mt-1 text-xs" style={{ color: 'var(--color-text-secondary)' }}>
          {t('settings.workingDirectoryHelp')}
        </p>
      </div>

      <details className="settings-advanced"><summary data-settings-section>{translateCurrent("ui.text.4756b0236276")}</summary><div className="settings-advanced-body space-y-4">
        <div><SettingsHelpIcon helpId="GeneralSettings:section0" />
          <p className="mt-1 text-xs text-[var(--color-text-secondary)]">{translateCurrent("ui.text.5d4691623343")}</p></div>        <div className="rounded-xl border border-[var(--color-border)] p-3 space-y-3">
          <div className="flex items-center justify-between gap-3"><div><div className="text-sm font-medium">{translateCurrent("ui.text.5af229aaf4a6")}</div><p className="mt-1 text-xs text-[var(--color-text-secondary)]">{translateCurrent("ui.text.d42fbcd9c179")}</p></div><SettingsFieldHelp helpId="GeneralSettings:action3" choice><button type="button" className="rounded-md px-3 py-1.5 text-xs" style={{background:'var(--color-bg-input)'}} onClick={refreshRuntimeEnvironments}>{translateCurrent("ui.text.daf5103f90cc")}</button></SettingsFieldHelp></div>
          {runtimeEnvironmentError && <p role="alert" className="text-xs text-[var(--color-danger)]">{runtimeEnvironmentError}</p>}
          <div className="grid gap-2 md:grid-cols-3">{runtimeEnvironments.map(item => <div key={item.id} className="rounded-lg border border-[var(--color-border)] p-3"><div className="flex items-center justify-between"><span className="text-sm">{item.label}</span><span className="text-xs" style={{color:item.available?'var(--color-success)':'var(--color-danger)'}}>{item.available?translateCurrent("ui.text.4d99c976beb8"):translateCurrent("ui.text.12129b289261")}</span></div><div className="mt-2 break-all text-xs text-[var(--color-text-secondary)]">{item.selectedPath || translateCurrent("ui.text.535677dccedd")}</div><div className="mt-2 text-[11px] text-[var(--color-text-secondary)]">{translateCurrent("ui.text.64af28c77281")} {item.candidates.length}  {translateCurrent("ui.text.d3ee02a769f1")} {item.searchOrder.join(' → ')}</div></div>)}</div>
        </div>
        <div className="flex items-center justify-between gap-4 border-b border-[var(--color-border)] pb-4">
          <div><div className="text-sm">{translateCurrent("ui.text.423f51a28678")}</div><p className="text-xs text-[var(--color-text-secondary)]">{translateCurrent("ui.text.9aa3385c70e1")}</p></div>
          <SettingsFieldHelp helpId="GeneralSettings:2"><select aria-label={translateCurrent("ui.text.423f51a28678")} className="theme-select rounded-lg px-3 py-2 text-sm" value={config?.runtime_preferences?.environment || 'native'} onChange={e => updateConfig({ runtime_preferences: { ...config?.runtime_preferences, environment:e.target.value } })}>
            <option value="native">{translateCurrent("ui.text.674c6816ffda")}</option><option value="wsl">WSL</option>
          </select></SettingsFieldHelp>
        </div>
        {config?.runtime_preferences?.environment === 'wsl' && <div className="space-y-3">
          {([['wslDistribution',translateCurrent("ui.text.09ec5a5cb688"),translateCurrent("ui.text.1b8a16c6f3d6")],['wslShell','Linux Shell','/bin/bash']] as const).map(([key,label,placeholder]) => <label key={key} className="flex items-center gap-4 text-sm"><span className="w-28 shrink-0">{label}</span><SettingsFieldHelp helpId="GeneralSettings:3"><input className="themed-input min-w-0 flex-1 rounded-lg px-3 py-2" value={config?.runtime_preferences?.[key] || ''} placeholder={placeholder} onChange={e => updateConfig({runtime_preferences:{...config?.runtime_preferences,[key]:e.target.value}})} /></SettingsFieldHelp></label>)}
        </div>}
        <div className="space-y-2 border-b border-[var(--color-border)] pb-4">
          <div className="text-sm">{translateCurrent("ui.text.8aa995fd145a")}</div>
          <p className="text-xs text-[var(--color-text-secondary)]">{translateCurrent("ui.text.6d146b20662f")}</p>
          <div className="flex gap-2"><SettingsFieldHelp helpId="GeneralSettings:4"><input aria-label={translateCurrent("ui.text.faf1ee3055a6")} className="themed-input min-w-0 flex-1 rounded-lg px-3 py-2 text-sm" value={cacheDirectory} placeholder={config?.runtime_preferences?.cacheDirectory || translateCurrent("ui.text.23cc3495e82c")} onChange={e=>setCacheDirectory(e.target.value)} /></SettingsFieldHelp><SettingsFieldHelp helpId="GeneralSettings:action4" choice><button type="button" disabled={migratingCache || !cacheDirectory.trim()} onClick={migrateCache} className="themed-btn-primary rounded-lg px-3 py-2 text-sm disabled:opacity-50">{migratingCache?translateCurrent("ui.text.39fc1575a5dd"):translateCurrent("ui.text.414cf92d8152")}</button></SettingsFieldHelp></div>
          <p className="text-xs text-[var(--color-text-secondary)]">{t('settings.persistence.migrationHelp')}</p>
          <SettingsFieldHelp helpId="GeneralSettings:action5" choice><button type="button" className="text-xs" onClick={()=>setStorageRefresh(value=>value+1)}>{t('settings.storage.refresh')}</button></SettingsFieldHelp>
          {storageError&&<p role="alert" className="text-xs text-[var(--color-danger)]">{storageError}</p>}
          {storageStatus && <div className="space-y-3 pt-2">{storageStatus.entries.map(entry => {
            const path=cleanWorkspacePath(entry.actual || entry.source);
            const key=`settings.storage.category.${entry.category}`;
            const translated=t(key);const label=translated===key?entry.category:translated;
            return <label key={entry.category} className="block text-sm">
              <span className="mb-1.5 block text-xs text-[var(--color-text-secondary)]">{label}</span>
              <div className="relative flex items-center">
                <SettingsFieldHelp helpId="GeneralSettings:5"><input aria-label={label} className="themed-input w-full rounded-lg px-3 py-2 pr-20 text-sm" style={{paddingRight:'88px'}} value={path} title={path} readOnly /></SettingsFieldHelp>
                <button type="button" className="absolute right-10 rounded-md px-3 py-1.5 text-xs" style={{background:'var(--color-bg-secondary)'}} disabled={migratingCache || !!entry.error} aria-label={t('settings.storage.changeLabel',{name:label})} onClick={()=>setChangingStorage({category:entry.category,label,path})}>{t('settings.storage.change')}</button>
              </div>
              {entry.error && <span role="alert" className="mt-1 block text-xs text-[var(--color-danger)]">{entry.error}</span>}
            </label>;
          })}</div>}

        </div>
        <label className="flex items-center justify-between gap-4">
          <div><div className="text-sm">{translateCurrent("ui.text.cdeb65de86db")}</div><p className="text-xs text-[var(--color-text-secondary)]">{translateCurrent("ui.text.12d34d0676a5")}</p></div>
          <SettingsFieldHelp helpId="GeneralSettings:6"><select aria-label={translateCurrent("ui.text.cdeb65de86db")} className="theme-select rounded-lg p-2 text-sm" value={config?.default_shell ?? ''} onChange={e => updateConfig({ default_shell: e.target.value || null })}>
            <option value="">{translateCurrent("ui.text.3b89fd6b0ced")}</option><option value="powershell">PowerShell</option><option value="bash">Bash</option>
          </select></SettingsFieldHelp>
        </label>
        {([
          ['powershellPath', translateCurrent("ui.text.bea08e218a7a"), translateCurrent("ui.text.b86931a93f85")],
          ['bashPath', translateCurrent("ui.text.7e90d4702fd7"), translateCurrent("ui.text.f6971b728dfe")],
          ['gitDirectory', translateCurrent("ui.text.b74bd6140484"), translateCurrent("ui.text.737ceb591987")],
          ['temporaryDirectory', translateCurrent("ui.text.c8eb0917ba6d"), translateCurrent("ui.text.1423fd66079b")],
          ['shellCacheDirectory', translateCurrent("ui.text.f9a5805ff7d2"), translateCurrent("ui.text.d58bf108e628")],
        ] as const).map(([key, label, description]) => (
          <label key={key} className="block border-t border-[var(--color-border)] pt-3">
            <span className="text-sm font-medium">{label}</span>
            <p className="mt-1 mb-2 text-xs text-[var(--color-text-secondary)]">{description}</p>
            <SettingsFieldHelp helpId="GeneralSettings:7" title={label} description={description}><input aria-label={label} className="themed-input w-full rounded-lg px-3 py-2 text-sm" placeholder={translateCurrent("ui.text.1cf36210736e")} value={config?.runtime_preferences?.[key] ?? ''}
              onChange={e => updateConfig({ runtime_preferences: { ...config?.runtime_preferences, [key]: e.target.value } })} /></SettingsFieldHelp>
          </label>
        ))}
        <p className="text-xs text-[var(--color-text-secondary)]">{translateCurrent("ui.text.f0e21a4cfbae")}</p>
      </div></details>

      {changingStorage && <WorkingDirectoryDialog title={t('settings.storage.changeLabel',{name:changingStorage.label})} description={t('settings.storage.changeHelp')} initialPath={changingStorage.path} onConfirm={path=>void changeStorageDirectory(path)} onCancel={()=>{if(!migratingCache)setChangingStorage(null);}} />}

      {showDirectoryDialog && (
        <WorkingDirectoryDialog
          title={t('settings.workingDirectory')}
          description={t('settings.workingDirectoryHelp')}
          initialPath={config?.working_directory || ''}
          onConfirm={handleConfirmDirectory}
          onCancel={() => setShowDirectoryDialog(false)}
        />
      )}
    </div>
  );
}
