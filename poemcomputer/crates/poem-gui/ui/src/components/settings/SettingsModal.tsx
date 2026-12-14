import { useI18n as useLocaleRefresh } from "../../i18n";
import { formatInvokeError } from '../../utils/errors';
import { SettingsPageOutline } from './SettingsPageOutline';
import './settingsLayout.css';
import { MemorySettings } from './MemorySettings';
import { PluginsSettings } from './PluginsSettings';
import { AppearanceSettings } from './AppearanceSettings';
import { useEffect, useRef, useState, useSyncExternalStore } from 'react';
import { findSettingTarget, normalizeSettingsSearch, searchSettings, getSettingsSearchEntries } from './settingsSearch';
import { Search, ArrowLeft, ArrowRight, Save, X, Key, Settings, Shield, BarChart3, Users, Plug, FileText, Database, Languages } from 'lucide-react';
import { useConfigStore } from '../../stores/useConfigStore';
import { useUIStore, type SettingsTab } from '../../stores/useUIStore';
import { GeneralSettings } from './GeneralSettings';
import { ApiSettings } from './ApiSettings';
import { PermissionsSettings } from './PermissionsSettings';
import { SecuritySettings } from './SecuritySettings';
import { PluginSlot } from '../plugins/PluginSlot';
import { InstalledPluginSettingsPage, useInstalledSettingsTabs } from '../plugins/InstalledPluginHost';
import { UsageSettings } from './UsageSettings';
import { AgentsSettings } from './AgentsSettings';
import { PromptTemplatesSettings } from './PromptTemplatesSettings';
import { CacheSettings } from './CacheSettings';
import { LanguageSettings } from './LanguageSettings';
import { useI18n } from '../../i18n';
import { applyTheme } from '../../utils/theme';
import { discardSettingsDrafts, flushSettingsDrafts, hasBusySettingsEditors, hasSettingsDrafts, settingsDraftRevision, subscribeSettingsDrafts } from './settingsDrafts';

interface SettingsModalProps {
  onClose: () => void;
}

const builtinNavigationGroups = [
  { key: 'basics', tabs: ['general', 'appearance', 'language'] },
  { key: 'ai', tabs: ['api', 'agents', 'prompts', 'memory', 'plugins'] },
  { key: 'system', tabs: ['permissions', 'security', 'cache', 'usage'] },
] as const;

type TabEntry = { id: SettingsTab; labelKey: string; icon: React.ReactNode; literal?: boolean };
const builtinTabs: TabEntry[] = [
  { id: 'appearance', labelKey: 'settings.general', icon: <Settings className="h-[18px] w-[18px]" /> },
  { id: 'memory', labelKey: 'settings.general', icon: <Database className="h-[18px] w-[18px]" /> },
  { id: 'general', labelKey: 'settings.general', icon: <Settings className="h-[18px] w-[18px]" /> },
  { id: 'api', labelKey: 'settings.api', icon: <Key className="h-[18px] w-[18px]" /> },
  { id: 'language', labelKey: 'settings.language', icon: <Languages className="h-[18px] w-[18px]" /> },
  { id: 'plugins', labelKey: 'settings.plugins', icon: <Plug className="h-[18px] w-[18px]" /> },
  { id: 'permissions', labelKey: 'settings.permissions', icon: <Shield className="h-[18px] w-[18px]" /> },
  { id: 'security', labelKey: 'settings.security', icon: <Shield className="h-[18px] w-[18px]" /> },
  { id: 'usage', labelKey: 'settings.usage', icon: <BarChart3 className="h-[18px] w-[18px]" /> },
  { id: 'agents', labelKey: 'settings.agents', icon: <Users className="h-[18px] w-[18px]" /> },
  { id: 'prompts', labelKey: 'settings.prompts', icon: <FileText className="h-[18px] w-[18px]" /> },
  { id: 'cache', labelKey: 'settings.cache', icon: <Database className="h-[18px] w-[18px]" /> },
];

/** Built-in tabs plus the settings tabs of installed plugins (for example Computer Use). */
function useSettingsLayout() {
  const installed = useInstalledSettingsTabs();
  const tabs: TabEntry[] = [
    ...builtinTabs,
    // Installed plugins bring their own title text, so labelKey carries the literal title.
    ...installed.map(tab => ({ id: tab.id, labelKey: tab.title, icon: <Plug className="h-[18px] w-[18px]" />, literal: true })),
  ];
  const navigationGroups = builtinNavigationGroups.map(group => ({
    key: group.key,
    tabs: [
      ...group.tabs,
      ...installed.filter(tab => tab.group === group.key).map(tab => tab.id),
    ] as readonly string[],
  }));
  return { tabs, navigationGroups, installed };
}

export function SettingsModal({ onClose }: SettingsModalProps) {
  useLocaleRefresh();
  const { tabs, navigationGroups, installed } = useSettingsLayout();
  const requestedTab = useUIStore((state) => state.settingsTab);
  const [activeTab, setActiveTab] = useState<SettingsTab>(requestedTab);
  useEffect(() => { setActiveTab(requestedTab); }, [requestedTab]);
  const [visitedTabs, setVisitedTabs] = useState(() => new Set<SettingsTab>([requestedTab]));
  useEffect(() => { setVisitedTabs(previous => new Set([...previous, activeTab])); }, [activeTab]);
  const [showOverwriteWarning, setShowOverwriteWarning] = useState(false);
  const [confirmClose, setConfirmClose] = useState(false);
  const [saveScope, setSaveScope] = useState<'user' | 'workspace'>('workspace');
  useSyncExternalStore(subscribeSettingsDrafts, settingsDraftRevision);
  const dirty = useConfigStore(state => state.dirty) || hasSettingsDrafts();
  const [submitting, setSubmitting] = useState(false);
  const saveNotice = useConfigStore(state => state.saveNotice);
  const settingsWorkspace = useConfigStore(state => state.settingsWorkspace);
  const modalRef = useRef<HTMLDivElement>(null);
  const contentRef = useRef<HTMLDivElement>(null);
  const searchRef = useRef<HTMLInputElement>(null);
  useEffect(() => { if (contentRef.current) contentRef.current.scrollTop = 0; }, [activeTab]);
  const [search, setSearch] = useState('');
  const [selectedResult, setSelectedResult] = useState(0);
  const [jump, setJump] = useState<{ tab: SettingsTab; title: string; settingId?: string; request: number } | null>(null);
  const { saveConfig, saveConfigToWorkspace, loadConfig, saving: storeSaving, hasWorkspaceConfig, discardChanges } = useConfigStore();
  const saving = storeSaving || submitting || hasBusySettingsEditors();
  const { addToast } = useUIStore();
  const { t } = useI18n();
  useEffect(() => { void loadConfig().catch(() => undefined); }, [loadConfig]);

  const tabTitle = (id: SettingsTab) => ['api', 'agents', 'prompts', 'permissions', 'security', 'cache', 'usage'].includes(id) ? t(`settings.redesign.nav.${id}`) : id === 'memory' ? t('settings.search.memory')
    : id === 'appearance' ? t('settings.search.appearance')
      : (() => { const entry = tabs.find(tab => tab.id === id); return entry?.literal ? entry.labelKey : t(entry?.labelKey ?? 'settings.general'); })();
  const query = normalizeSettingsSearch(search);
  const allEntries = [
    ...tabs.map(tab => ({ tab: tab.id, title: tabTitle(tab.id), keywords: '', settingId: undefined as string | undefined })),
    ...getSettingsSearchEntries().map(entry => ({ tab: entry.tab, title: entry.key ? t(entry.key) : entry.text!, keywords: entry.keywords ?? '', settingId: entry.settingId })),
    ...installed.flatMap(tab => tab.keywords.length ? [{ tab: tab.id, title: tab.title, keywords: tab.keywords.join(' '), settingId: undefined as string | undefined }] : []),
  ];
  const results = searchSettings(allEntries, query, tabTitle);
  const selectResult = (result: { tab: SettingsTab; title: string; settingId?: string }) => {
    setActiveTab(result.tab);
    setSearch('');
    setSelectedResult(0);
    setJump({ tab: result.tab, title: result.title, settingId: result.settingId, request: Date.now() });
  };
  const markMatch = (text: string) => {
    const start = text.toLocaleLowerCase().indexOf(search.trim().toLocaleLowerCase());
    if (start < 0 || !query) return text;
    return <>{text.slice(0, start)}<mark className="settings-search-match">{text.slice(start, start + search.trim().length)}</mark>{text.slice(start + search.trim().length)}</>;
  };

  useEffect(() => {
    if (!jump || jump.tab !== activeTab || !contentRef.current || query) return;
    const root = contentRef.current.querySelector<HTMLElement>('[data-settings-active="true"]') || contentRef.current;
    let highlighted: HTMLElement | undefined;
    let previousTabIndex: string | null = null;
    let clearHighlight: ReturnType<typeof setTimeout> | undefined;
    const highlight = (target: HTMLElement) => {
      if (highlighted) return;
      highlighted = target;
      for (let parent = target.parentElement; parent && parent !== root; parent = parent.parentElement) {
        if (parent instanceof HTMLDetailsElement) parent.open = true;
      }
      const row = target.matches('label[for]') ? target.parentElement ?? target : target;
      highlighted = row;
      previousTabIndex = row.getAttribute('tabindex');
      row.classList.add('settings-search-target');
      row.setAttribute('tabindex', '-1');
      row.focus({ preventScroll: true });
      row.scrollIntoView({ block: 'center', behavior: window.matchMedia('(prefers-reduced-motion: reduce)').matches ? 'auto' : 'smooth' });
      clearHighlight = setTimeout(() => row.classList.remove('settings-search-target'), 3500);
    };
    const locate = () => {
      const target = findSettingTarget(root, jump.title, jump.settingId);
      if (target) highlight(target);
    };
    const frame = requestAnimationFrame(locate);
    const observer = new MutationObserver(locate);
    observer.observe(root, { childList: true, subtree: true });
    const fallback = setTimeout(() => {
      observer.disconnect();
      if (!highlighted) highlight(root.querySelector<HTMLElement>('h2,h3,h4') ?? root.firstElementChild as HTMLElement ?? root);
    }, 1800);
    return () => {
      cancelAnimationFrame(frame);
      observer.disconnect();
      clearTimeout(fallback);
      if (clearHighlight) clearTimeout(clearHighlight);
      highlighted?.classList.remove('settings-search-target');
      if (highlighted) {
        if (previousTabIndex === null) highlighted.removeAttribute('tabindex');
        else highlighted.setAttribute('tabindex', previousTabIndex);
      }
    };
  }, [jump, activeTab, query]);

  const doSaveGlobal = async () => {
    if (submitting) return;
    setSubmitting(true);
    try {
      await flushSettingsDrafts({scope:'user',workspace:settingsWorkspace});
      const latestConfig = useConfigStore.getState().config;
      if (!latestConfig) {
        addToast({ type: 'error', message: '配置尚未加载完成，无法保存，请关闭设置后重试' });
        return;
      }
      await saveConfig(latestConfig, 'user');

    } catch (error) {
      console.error('Failed to save global config:', error);
      addToast({ type: 'error', message: formatInvokeError(error) });
    } finally { setSubmitting(false); }
  };

  const handleSaveGlobal = async () => {
    const workspaceExists = hasWorkspaceConfig;
    if (workspaceExists) {
      setShowOverwriteWarning(true);
      return;
    }
    await doSaveGlobal();
  };

  const handleSaveWorkspace = async () => {
    if (submitting) return;
    setSubmitting(true);
    try {
      await flushSettingsDrafts({scope:'workspace',workspace:settingsWorkspace});
      const latestConfig = useConfigStore.getState().config;
      if (!latestConfig) {
        addToast({ type: 'error', message: '配置尚未加载完成，无法保存，请关闭设置后重试' });
        return;
      }
      await saveConfigToWorkspace(latestConfig);

    } catch (error) {
      console.error('Failed to save workspace config:', error);
      addToast({ type: 'error', message: formatInvokeError(error) });
    } finally { setSubmitting(false); }
  };

  const handleCancel = () => {
    discardChanges();
    discardSettingsDrafts();
    onClose();
    void loadConfig()
      .then(() => applyTheme(useConfigStore.getState().config?.theme))
      .catch((error) => {
        console.error('Failed to restore persisted config after cancelling settings:', error);
      });
  };

  const requestClose = () => { if (saving) return; if (useConfigStore.getState().dirty || hasSettingsDrafts()) setConfirmClose(true); else onClose(); };
  useEffect(() => {
    const keydown = (event: KeyboardEvent) => {
      if (event.defaultPrevented) return;
      if (document.querySelector('dialog[open]')) return;
      if (!confirmClose && !showOverwriteWarning && document.querySelector('[role="dialog"]:not(.settings-modal-shell)')) return;
      if (event.key === 'Tab') {
        const focusRoot = confirmClose ? document.querySelector('.settings-close-dialog') : showOverwriteWarning ? document.querySelector('.settings-overwrite-dialog') : modalRef.current;
        const controls = Array.from(focusRoot?.querySelectorAll<HTMLElement>('button:not(:disabled),input:not(:disabled),select:not(:disabled),textarea:not(:disabled),summary,[tabindex="0"]') || []).filter(node => node.getClientRects().length > 0 && !node.closest('[hidden]'));
        const first = controls[0], last = controls[controls.length - 1];
        if (event.shiftKey && document.activeElement === first) { event.preventDefault(); last?.focus(); }
        else if (!event.shiftKey && document.activeElement === last) { event.preventDefault(); first?.focus(); }
      }
      if (!confirmClose && !showOverwriteWarning && (event.ctrlKey || event.metaKey) && event.key.toLowerCase() === 'f') { event.preventDefault(); searchRef.current?.focus(); }
      if (event.key === 'Escape') { event.preventDefault(); if (query) setSearch(''); else if (showOverwriteWarning) setShowOverwriteWarning(false); else if (confirmClose) setConfirmClose(false); else requestClose(); }
    };
    window.addEventListener('keydown', keydown);
    return () => window.removeEventListener('keydown', keydown);
  }, [query, saving, showOverwriteWarning, confirmClose]);

  useEffect(() => { const previous = document.activeElement as HTMLElement | null; searchRef.current?.focus(); return () => previous?.focus(); }, []);

  return (
    <>
      <div ref={modalRef} role="dialog" aria-modal="true" aria-labelledby="settings-dialog-title"
        className="flex settings-modal-shell settings-page">
        <div className="settings-sidebar"
          style={{
            width: '220px',
            minWidth: '168px',
            backgroundColor: 'color-mix(in srgb, var(--glass-bg-soft) 86%, transparent)',
            borderRight: '1px solid color-mix(in srgb, var(--color-border) 72%, transparent)',
            padding: '12px',
            display: 'flex',
            flexDirection: 'column',
            overflow: 'hidden',
          }}
        >
          <div className="settings-sidebar-header" data-no-modal-drag="true">
            <h2 id="settings-dialog-title" style={{ color: 'var(--color-text-primary)', fontSize: '16px', fontWeight: '620' }}>
              {t('settings.title')}
            </h2>
            <button type="button" aria-label={t('settings.page.back')} title={t('settings.page.back')}
              onClick={requestClose} disabled={saving} className="settings-back-button transition-smooth">
              <ArrowLeft size={18} aria-hidden="true" />
            </button>
          </div>
          <div className="settings-search-field" data-no-modal-drag="true">
            <Search size={15} aria-hidden="true" />
            <input ref={searchRef} type="search" value={search} aria-label={t('settings.search.placeholder')} placeholder={t('settings.search.placeholder')}
              aria-controls={query ? 'settings-search-results' : undefined}
              onChange={event => { setSearch(event.target.value); setSelectedResult(0); setJump(null); }}
              onKeyDown={event => {
                if (event.nativeEvent.isComposing) return;
                if (event.key === 'Escape') { event.preventDefault(); event.stopPropagation(); setSearch(''); }
                if (!results.length) return;
                if (event.key === 'ArrowDown' || event.key === 'ArrowUp') {
                  event.preventDefault();
                  const next = (selectedResult + (event.key === 'ArrowDown' ? 1 : -1) + results.length) % results.length;
                  setSelectedResult(next);
                  document.getElementById(`settings-search-result-${next}`)?.scrollIntoView({ block: 'nearest' });
                }
                if (event.key === 'Enter') { event.preventDefault(); selectResult(results[Math.min(selectedResult, results.length - 1)]); }
              }} />
            {search && <button type="button" aria-label={t('settings.search.clear')} onClick={() => { setSearch(''); searchRef.current?.focus(); }}><X size={14} /></button>}
          </div>
          <nav aria-label={t('settings.title')} className="settings-navigation" data-no-modal-drag="true" style={{ flex: 1, display: 'flex', flexDirection: 'column', gap: '2px', overflowY: 'auto' }}>
            {navigationGroups.map(group => <div className="settings-nav-group" key={group.key}><p className="settings-nav-group-title">{t(`settings.redesign.group.${group.key}`)}</p>{group.tabs.map(id => tabs.find(tab => tab.id === id)!).map(tab => (
              <button
                key={tab.id}
                aria-current={activeTab === tab.id ? 'page' : undefined}
                onClick={() => { setActiveTab(tab.id); setSearch(''); setJump(null); }}
                className="settings-nav-item transition-smooth"
                style={{
                  display: 'flex',
                  alignItems: 'center',
                  gap: '10px',
                  padding: '8px 10px',
                  borderRadius: '6px',
                  minHeight: '36px',
                  borderLeft: activeTab === tab.id ? '2px solid var(--color-text-primary)' : '2px solid transparent',
                  backgroundColor: activeTab === tab.id ? 'var(--hover-bg)' : 'transparent',
                  color: activeTab === tab.id ? 'var(--color-text-primary)' : 'var(--color-text-secondary)',
                  cursor: 'pointer',
                  fontSize: '13px',
                  textAlign: 'left',
                }}
              >
                {tab.icon}
                <span style={{ fontSize: '13px', overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap' }}>{tabTitle(tab.id)}</span>
              </button>
            ))}</div>)}
            <PluginSlot name="settings.nav.footer" className="flex flex-col gap-1 px-2 py-2" />
          </nav>
        </div>

        <div style={{ flex: 1, display: 'flex', flexDirection: 'column', minWidth: 0, minHeight: 0 }}>
          {query && <div id="settings-search-results" className="settings-search-results" aria-label={t('settings.search.results')}>
            <p className="text-sm mb-3 opacity-70" role="status">{results.length ? t('settings.search.count', { count: results.length }) : t('settings.search.empty')}</p>
            {results.map((result, index) => <button type="button" id={`settings-search-result-${index}`} key={`${result.tab}:${result.title}`}
              className={`settings-search-result ${selectedResult === index ? 'is-selected' : ''}`}
              onFocus={() => setSelectedResult(index)} onClick={() => selectResult(result)}>
              <span className="min-w-0"><span className="block text-xs opacity-60 mb-1">{tabTitle(result.tab)}</span><span className="block break-words">{markMatch(result.title)}</span></span>
              <ArrowRight size={16} aria-hidden="true" className="shrink-0" />
            </button>)}
          </div>}
          {!query && <SettingsPageOutline contentRef={contentRef} activeTab={activeTab} />}
          <div ref={contentRef} hidden={Boolean(query)} className="settings-content settings-interactive-scope" style={{ flex: 1, overflow: 'auto', padding: '24px clamp(18px, 4vw, 56px)', color: 'var(--color-text-primary)', minHeight: 0 }}>
            {visitedTabs.has('memory') && <div hidden={activeTab !== 'memory'} data-settings-active={activeTab === 'memory'}><MemorySettings /></div>}
            {visitedTabs.has('appearance') && <div hidden={activeTab !== 'appearance'} data-settings-active={activeTab === 'appearance'}><AppearanceSettings /></div>}
            {visitedTabs.has('general') && <div hidden={activeTab !== 'general'} data-settings-active={activeTab === 'general'}><GeneralSettings /></div>}
            {visitedTabs.has('api') && <div hidden={activeTab !== 'api'} data-settings-active={activeTab === 'api'}><ApiSettings /></div>}
            {visitedTabs.has('language') && <div hidden={activeTab !== 'language'} data-settings-active={activeTab === 'language'}><LanguageSettings /></div>}
            {visitedTabs.has('plugins') && <div hidden={activeTab !== 'plugins'} data-settings-active={activeTab === 'plugins'}><PluginsSettings /></div>}
            {visitedTabs.has('permissions') && <div hidden={activeTab !== 'permissions'} data-settings-active={activeTab === 'permissions'}><PermissionsSettings /></div>}
            {visitedTabs.has('security') && <div hidden={activeTab !== 'security'} data-settings-active={activeTab === 'security'}><SecuritySettings /></div>}
            {installed.map(tab => visitedTabs.has(tab.id) && <div key={tab.id} hidden={activeTab !== tab.id} data-settings-active={activeTab === tab.id}><InstalledPluginSettingsPage pluginId={tab.pluginId} /></div>)}
            {visitedTabs.has('usage') && <div hidden={activeTab !== 'usage'} data-settings-active={activeTab === 'usage'}><UsageSettings /></div>}
            {visitedTabs.has('agents') && <div hidden={activeTab !== 'agents'} data-settings-active={activeTab === 'agents'}><AgentsSettings /></div>}
            {visitedTabs.has('prompts') && <div hidden={activeTab !== 'prompts'} data-settings-active={activeTab === 'prompts'}><PromptTemplatesSettings /></div>}
            {visitedTabs.has('cache') && <div hidden={activeTab !== 'cache'} data-settings-active={activeTab === 'cache'}><CacheSettings /></div>}
          </div>

          <footer className="settings-footer">
            <div className="settings-save-status" role="status"><span className={dirty ? 'is-dirty' : ''} />{dirty ? t('settings.redesign.unsaved') : t('settings.redesign.upToDate')}<small>{saveNotice || t('settings.redesign.saveHelp')}</small></div>
            <div className="settings-footer-actions">
              <label className="settings-save-scope"><span>{t('settings.redesign.saveTo')}</span><select className="themed-input" value={saveScope} disabled={saving} onChange={event => setSaveScope(event.target.value as 'user' | 'workspace')}><option value="workspace">{t('settings.redesign.scope.workspace')}</option><option value="user">{t('settings.redesign.scope.user')}</option></select></label>
              <button type="button" className="themed-btn-secondary" disabled={!dirty || saving} onClick={() => { discardChanges(); discardSettingsDrafts(); }}>{t('settings.redesign.discard')}</button>
              <button type="button" className="themed-btn-primary inline-flex items-center gap-2" disabled={saving} onClick={() => void (saveScope === 'user' ? handleSaveGlobal() : handleSaveWorkspace())}><Save size={16} />{saving ? t('common.saving') : t('settings.redesign.save')}</button>
            </div>
          </footer>
        </div>
      </div>

    {confirmClose && <div className="settings-close-overlay"><section className="settings-close-dialog" role="alertdialog" aria-modal="true" aria-labelledby="settings-close-title"><h3 id="settings-close-title">{t('settings.redesign.closeTitle')}</h3><p>{t('settings.redesign.closeHelp')}</p><div><button type="button" className="themed-btn-secondary" autoFocus onClick={() => { setConfirmClose(false); requestAnimationFrame(() => searchRef.current?.focus()); }}>{t('settings.redesign.keepEditing')}</button><button type="button" className="themed-btn-primary" onClick={handleCancel}>{t('settings.redesign.discardClose')}</button></div></section></div>}
    {/* 覆盖全局配置警告弹窗 */}
    {showOverwriteWarning && (
      <div
        className="fixed inset-0 flex items-center justify-center"
        style={{ zIndex: 9050, backgroundColor: 'rgba(0,0,0,0.5)' }}
        onClick={() => setShowOverwriteWarning(false)}
      >
        <div
          className="modal-content modal-surface glass-dialog settings-overwrite-dialog"
          role="alertdialog" aria-modal="true" aria-labelledby="settings-overwrite-title"
          style={{
            width: 'min(440px, calc(100vw - 24px))',
            padding: '24px',
            borderRadius: '12px',
          }}
          onClick={(e) => e.stopPropagation()}
        >
          <h3 id="settings-overwrite-title" style={{ color: 'var(--color-text-primary)', fontSize: '16px', fontWeight: '620', marginBottom: '12px' }}>
            {t('settings.overwriteGlobalWarningTitle')}
          </h3>
          <p style={{ color: 'var(--color-text-secondary)', fontSize: '14px', lineHeight: '1.6', marginBottom: '20px' }}>
            {t('settings.overwriteGlobalWarningMessage')}
          </p>
          <div style={{ display: 'flex', justifyContent: 'flex-end', gap: '10px' }}>
            <button
              autoFocus onClick={() => setShowOverwriteWarning(false)}
              className="transition-smooth themed-btn-secondary"
            >
              {t('common.cancel')}
            </button>
            <button
              onClick={async () => {
                setShowOverwriteWarning(false);
                await doSaveGlobal();
              }}
              className="themed-btn-primary inline-flex items-center gap-2"
              style={{ backgroundColor: 'var(--color-error, #ef4444)', borderColor: 'var(--color-error, #ef4444)' }}
            >
              {t('settings.overwriteGlobalConfirm')}
            </button>
          </div>
        </div>
      </div>
    )}
    </>
  );
}
