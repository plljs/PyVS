import {PluginWorkspaceScope,type PluginWorkspaceToken} from '../../utils/pluginWorkspaceScope';
import {PluginResourceUsagePanel} from '../plugins/PluginResourceUsagePanel';
import {PluginContributionManager} from '../plugins/PluginContributionManager';
import {PluginSourcePolicy} from '../plugins/PluginSourcePolicy';
import { translateCurrent, useI18n as useLocaleRefresh } from "../../i18n";
import { hasOpenablePage, openPluginPage } from '../../utils/pluginNavigation';
import { PluginIcon } from '../common/PluginIcon';
import { SettingsHelpIcon } from './SettingsFieldHelp';
import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import { PluginMarketplaceModal } from '../common/PluginMarketplaceModal';
import { PluginRemoveDialog, type PluginDataChoice } from '../common/PluginRemoveDialog';
import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { ArrowLeft, ChevronDown, Copy, ExternalLink, Loader2, PlugZap, Power, RefreshCw, Search, Settings2, Store, Trash2 } from 'lucide-react';
import { loadPluginCatalog, toggleExtension, filterExtensions, type InstalledExtension, type PluginKind, type ExtensionOrigin, type PluginStatusFilter } from '../../utils/pluginCatalog';
import { useConfigStore, effectiveSettingsWorkspace } from '../../stores/useConfigStore';
import { useUIStore } from '../../stores/useUIStore';
import { formatInvokeError } from '../../utils/errors';
import { useI18n } from '../../i18n';
import { normalizeDisplayPath } from '../../utils/pathDisplay';
import { McpConnectionsPanel } from '../plugins/McpConnectionsPanel';
import { PluginPermissionEditor } from '../plugins/PluginPermissionEditor';
import { PluginChatMode } from '../plugins/PluginChatMode';

export function PluginsSettings() {
  useLocaleRefresh();
  const { t } = useI18n();
  const workspace = useConfigStore(state => state.config?.working_directory);
  const [marketplace, setMarketplace] = useState(false);
  const [detailsOwner,setDetailsOwner]=useState('');
  const [items, setItems] = useState<InstalledExtension[]>([]);
  const [diagnostics, setDiagnostics] = useState<string[]>([]);
  const [loading, setLoading] = useState(true);
  const [pending, setPending] = useState<string | null>(null);
  const [removeTarget, setRemoveTarget] = useState<InstalledExtension | null>(null);
  const [query, setQuery] = useState('');
  const [kind, setKind] = useState<'all' | PluginKind>('all');
  const [origin, setOrigin] = useState<'all' | ExtensionOrigin>('all');
  const [status, setStatus] = useState<PluginStatusFilter>('all');
  const [expanded, setExpanded] = useState<Set<string>>(new Set());
  const generation = useRef(0);
  const workspaceScope=useRef(new PluginWorkspaceScope(workspace??''));workspaceScope.current.sync(workspace??'');
  const isCurrentScope=(token:PluginWorkspaceToken)=>workspaceScope.current.isCurrent(token,useConfigStore.getState().config?.working_directory??'');
  const pendingRequest=useRef<string|null>(null);
  const [catalogOwner,setCatalogOwner]=useState<PluginWorkspaceToken|null>(null);
  const catalogCurrent=catalogOwner!==null&&isCurrentScope(catalogOwner);
  useEffect(()=>{workspaceScope.current.mount();const stop=useConfigStore.subscribe(state=>workspaceScope.current.sync(state.config?.working_directory??''));return()=>{stop();workspaceScope.current.unmount();};},[]);

  const refresh = useCallback(async () => {
    const scope=workspaceScope.current.capture();
    const token=++generation.current;
    const current=()=>token===generation.current&&isCurrentScope(scope);
    setLoading(true);
    try {const result=await loadPluginCatalog();if(current()){setCatalogOwner(scope);setItems(result.items);setDiagnostics(result.diagnostics);}}
    catch(error){if(current()){setCatalogOwner(scope);setItems([]);setDiagnostics([formatInvokeError(error)]);}}
    finally{if(current())setLoading(false);}
  },[]);
  useEffect(()=>{pendingRequest.current=null;setPending(null);setRemoveTarget(null);setItems([]);setDiagnostics([]);setCatalogOwner(null);void refresh();const changed=()=>{void refresh();};let active=true;let stop:undefined|(()=>void);window.addEventListener('poem-plugin-catalog-changed',changed);window.addEventListener('poem-plugin-host-grants-changed',changed);void listen('plugin-host-grants-changed',changed).then(unlisten=>{if(active)stop=unlisten;else unlisten();});
    return()=>{active=false;generation.current++;stop?.();window.removeEventListener('poem-plugin-catalog-changed',changed);window.removeEventListener('poem-plugin-host-grants-changed',changed);};},[refresh,workspace]);
  const filtered=useMemo(()=>filterExtensions(catalogCurrent?items:[],query,kind,origin,status),[catalogCurrent,items,query,kind,origin,status]);
  const mutate=async(item:InstalledExtension,connect:boolean)=>{
    if(pendingRequest.current||pending||loading||!catalogCurrent||!catalogOwner||!isCurrentScope(catalogOwner))return;
    const requestId=crypto.randomUUID();pendingRequest.current=requestId;
    const scope=workspaceScope.current.capture();
    const current=()=>pendingRequest.current===requestId&&isCurrentScope(scope);
    setPending(`${item.kind}:${item.id}`);
    let committed=false;
    try {
      if(connect)await invoke('connect_mcp_server',{serverId:item.runtimeId,expectedWorkspace:effectiveSettingsWorkspace()||workspace||''});
      else await toggleExtension(item);
      committed=true;
      if(!current())return;
      try{await useConfigStore.getState().loadConfig();}
      catch(error){if(current())useUIStore.getState().addToast({type:'info',message:t('plugins.marketplace.committedRefreshFailed',{error:formatInvokeError(error)})});}
      if(!current())return;
      await refresh();
      if(current()&&connect)useUIStore.getState().addToast({type:'success',message:t('gui.mcpActionSucceeded',{name:item.name,action:t('mcp.quickStart')})});
    }catch(error){if(current())useUIStore.getState().addToast({type:committed?'info':'error',message:committed?t('plugins.marketplace.committedRefreshFailed',{error:formatInvokeError(error)}):formatInvokeError(error)});}
    finally{
      if(connect)window.dispatchEvent(new Event('poem-plugin-catalog-changed'));
      if(pendingRequest.current===requestId){pendingRequest.current=null;if(isCurrentScope(workspaceScope.current.capture()))setPending(null);}
    }
  };
  const toggle=(item:InstalledExtension)=>mutate(item,false);
  const connectMcp=(item:InstalledExtension)=>mutate(item,true);
  const uninstall = async (choice: PluginDataChoice) => {
    const item = removeTarget;
    if (!item || item.kind !== 'plugin' || !item.manageSupported || pendingRequest.current || pending || loading || !catalogCurrent) return;
    const requestId=crypto.randomUUID();pendingRequest.current=requestId;
    const scope=workspaceScope.current.capture();
    const current=()=>pendingRequest.current===requestId&&isCurrentScope(scope);
    const itemKey=keyOf(item);
    setPending(itemKey);
    let committed=false;
    try {
      await invoke('manage_plugin',{action:'remove',source:null,pluginId:item.id,data:choice});
      committed=true;
      window.dispatchEvent(new Event('poem-plugin-catalog-changed'));
      if(!current())return;
      setRemoveTarget(null);
      setDetailsOwner(owner=>owner===item.id?'':owner);
      await refresh();
      if(current())useUIStore.getState().addToast({type:'success',message:t('plugins.settings.uninstallSucceeded',{name:item.name})});
    } catch(error) {
      if(current())useUIStore.getState().addToast({type:committed?'info':'error',message:committed?t('plugins.marketplace.committedRefreshFailed',{error:formatInvokeError(error)}):formatInvokeError(error)});
    } finally {
      window.dispatchEvent(new Event('poem-plugin-catalog-changed'));
      if(pendingRequest.current===requestId){pendingRequest.current=null;if(isCurrentScope(workspaceScope.current.capture()))setPending(null);}
    }
  };
  const label = (item: InstalledExtension) => {
    const id = item.id === 'builtin:poem-core' ? 'core' : item.id.startsWith('bundle:') ? item.id.slice(7) : '';
    if (!id) return item.name;
    const key = `plugins.settings.package.${id}`; const translated = t(key);
    return translated === key ? item.name : translated;
  };
  const stateLabel = (value: string) => {
    const key = `plugins.settings.state.${value}`; const translated = t(key);
    return translated === key ? t('plugins.settings.state.unknown') : translated;
  };
  const description = (item: InstalledExtension) => item.id === 'builtin:poem-core'
    ? t('plugins.settings.coreDescription') : item.id.startsWith('bundle:')
    ? t('plugins.settings.packageDescription') : item.description.includes('runtime snapshot contains this server')
    ? t('plugins.settings.snapshot') : item.description;
  const detail = (item: InstalledExtension) => {
    if (!item.detail || item.detail === item.description || ['bundled', 'builtin', 'skills', 'plugin'].includes(item.detail)) return '';
    if (item.detail.includes('MCP connections can be configured')) return t('plugins.settings.connectionHint');
    return item.detail;
  };
  const copyPath = async (path: string) => {
    try { await navigator.clipboard.writeText(normalizeDisplayPath(path)); useUIStore.getState().addToast({ type: 'success', message: t('plugins.settings.copied') }); }
    catch (error) { useUIStore.getState().addToast({ type: 'error', message: formatInvokeError(error) }); }
  };
  const keyOf = (item: InstalledExtension) => `${item.kind}:${item.id}`;
  const selected=items.find(item=>item.id===detailsOwner&&item.kind==='plugin');
  const settingsTab=selected?.ui?.settingsTab as {id?:unknown}|undefined;
  const iconButton='inline-flex h-8 w-8 items-center justify-center rounded-md hover:bg-[var(--color-bg-main)] disabled:opacity-40';
  return <div className="plugin-settings space-y-3">
    <header className="flex items-center justify-between gap-2"><h3 className="text-base font-semibold">{selected?label(selected):t('plugins.settings.installed')} <SettingsHelpIcon helpId="PluginsSettings:section0" /></h3><div className="flex items-center gap-1"><button type="button" className={iconButton} onClick={()=>setMarketplace(true)} aria-label={t('plugins.settings.manage')} title={t('plugins.settings.manage')}><Store size={16}/></button><button type="button" className={iconButton} onClick={()=>void refresh()} disabled={loading} aria-label={t('common.refresh')} title={t('common.refresh')}><RefreshCw className={`h-4 w-4 ${loading?'animate-spin':''}`}/></button></div></header>
    {marketplace&&<PluginMarketplaceModal onClose={()=>{setMarketplace(false);void refresh();}}/>}
    {selected?<section className="space-y-4"><button type="button" className="inline-flex items-center gap-1 text-xs opacity-75 hover:opacity-100" onClick={()=>setDetailsOwner('')}><ArrowLeft size={15}/>{t('plugins.settings.installed')}</button>
      <div className="flex items-center gap-3 border-b pb-3" style={{borderColor:'var(--color-border)'}}><PluginIcon kind={selected.kind} iconUrl={selected.iconUrl} name={label(selected)}/><div className="min-w-0 flex-1"><div className="font-medium">{label(selected)}{selected.version&&<span className="ml-2 text-xs opacity-60">v{selected.version}</span>}</div><div className="mt-1 text-xs opacity-65">{selected.categories.map(category=>t(`plugins.marketplace.kind.${category}`)).join(' · ')} · {t(`plugins.marketplace.origin.${selected.origin}`)} · {stateLabel(selected.status)}</div></div>{hasOpenablePage(selected)&&<button type="button" className={iconButton} onClick={()=>openPluginPage(selected)} disabled={!selected.enabled} title={translateCurrent('ui.text.f26b74ea65c7')} aria-label={translateCurrent('ui.text.f26b74ea65c7')}><ExternalLink size={16}/></button>}</div>
      <p className="text-sm" style={{color:'var(--color-text-secondary)'}}>{description(selected)}</p>
      {typeof settingsTab?.id==='string'&&selected.enabled&&<button type="button" className="inline-flex items-center gap-2 rounded-md border px-3 py-2 text-sm" style={{borderColor:'var(--color-border)'}} onClick={()=>useUIStore.getState().openSettings(settingsTab.id as string)}><Settings2 size={16}/>{t('settings.plugins')}</button>}
      {selected.kind==='plugin'&&<div className="space-y-3"><section className="rounded-md border p-3" style={{borderColor:'var(--color-border)'}}><h4 className="mb-2 text-sm font-medium">{t('plugins.settings.permissions')}</h4><p className="mb-2 text-xs opacity-70">{selected.hostPermissions?t('plugins.settings.permissionSummary',{declared:selected.hostPermissions.declaredScopes,granted:selected.hostPermissions.blanketGrants,rules:selected.hostPermissions.customRules}):t('plugins.settings.permissionSummaryUnavailable')}</p><PluginPermissionEditor pluginId={selected.id}/></section><PluginChatMode pluginId={selected.id}/><section className="rounded-md border p-3" style={{borderColor:'var(--color-border)'}}><h4 className="mb-2 text-sm font-medium">{t('plugins.settings.data')}</h4><PluginContributionManager pluginId={selected.id}/></section><section className="rounded-md border p-3" style={{borderColor:'var(--color-border)'}}><h4 className="mb-2 text-sm font-medium">{t('plugins.settings.technical')}</h4>{selected.source&&<div className="flex items-center gap-2 text-xs"><span className="min-w-0 flex-1 truncate font-mono" title={normalizeDisplayPath(selected.source)}>{normalizeDisplayPath(selected.source)}</span><button type="button" className={iconButton} onClick={()=>void copyPath(selected.source!)} aria-label={t('plugins.settings.copyPath')} title={t('plugins.settings.copyPath')}><Copy size={15}/></button></div>}{detail(selected)&&<p className="mt-2 whitespace-pre-wrap break-words text-xs">{detail(selected)}</p>}{selected.preflight?.checks.some(check=>check.status!=='pass')&&<ul className="mt-2 list-disc space-y-1 pl-4 text-xs">{selected.preflight.checks.filter(check=>check.status!=='pass').map(check=><li key={check.code}>{check.message}{check.remediation?' · '+check.remediation:''}</li>)}</ul>}</section></div>}
      {selected.capabilities.length>0&&<section><h4 className="mb-1 text-xs font-medium">{t('plugins.settings.capabilities')}</h4><div className="flex flex-wrap gap-1">{selected.capabilities.map(value=><span key={value} className="rounded px-1.5 py-0.5 text-[11px]" style={{background:'var(--color-bg-main)'}}>{value}</span>)}</div></section>}
      {selected.children.length>0&&<section className="space-y-2"><h4 className="text-sm font-medium">{t('plugins.settings.components')} ({selected.children.length})</h4>{selected.children.map(child=><div key={keyOf(child)} className="flex items-center gap-2 border-t py-2 text-xs" style={{borderColor:'var(--color-border)'}}><span className="min-w-0 flex-1 truncate">{child.name} · {t(`plugins.marketplace.kind.${child.kind}`)}</span><button type="button" className={iconButton} disabled={!child.toggleSupported||loading||pending!==null} onClick={()=>void toggle(child)} title={t(child.enabled?'common.enabled':'common.disabled')} aria-label={`${child.name}: ${t(child.enabled?'common.enabled':'common.disabled')}`}><Power size={15}/></button></div>)}</section>}
      <details className="rounded-md border p-3" style={{borderColor:'var(--color-border)'}}><summary className="cursor-pointer text-sm">{t('plugins.settings.resourceUsage')}</summary><div className="mt-3"><PluginResourceUsagePanel/></div></details>
    </section>:<><label className="flex h-10 items-center gap-2 rounded-md border px-3" style={{borderColor:'var(--color-border)',background:'var(--color-bg-input)'}}><Search size={16} className="shrink-0 opacity-60"/><input value={query} onChange={event=>setQuery(event.target.value)} placeholder={t('plugins.settings.search')} aria-label={t('plugins.settings.search')} className="min-w-0 flex-1 bg-transparent text-sm outline-none"/></label>
      <div className="flex min-w-0 items-center gap-2"><select className="themed-input min-w-0 flex-1 rounded-md px-2 py-2 text-xs" aria-label={t('plugins.settings.category')} value={kind} onChange={e=>setKind(e.target.value as typeof kind)}>{(['all','skill','mcp','plugin'] as const).map(value=><option key={value} value={value}>{t(`plugins.marketplace.kind.${value}`)}</option>)}</select><select className="themed-input min-w-0 flex-1 rounded-md px-2 py-2 text-xs" aria-label={t('plugins.settings.origin')} value={origin} onChange={e=>setOrigin(e.target.value as typeof origin)}>{(['all','builtin','bundled','third_party'] as const).map(value=><option key={value} value={value}>{t(`plugins.marketplace.origin.${value}`)}</option>)}</select><select className="themed-input min-w-0 flex-1 rounded-md px-2 py-2 text-xs" aria-label={t('plugins.settings.status')} value={status} onChange={e=>setStatus(e.target.value as typeof status)}>{(['all','enabled','disabled','attention'] as const).map(value=><option key={value} value={value}>{t(`plugins.settings.filter.${value}`)}</option>)}</select><span className="shrink-0 text-xs opacity-60">{t('plugins.settings.count',{shown:filtered.length,total:catalogCurrent?items.length:0})}</span></div>
      {catalogCurrent&&diagnostics.length>0&&<details className="rounded-md border p-2 text-xs" style={{borderColor:'var(--color-border)'}}><summary className="cursor-pointer">{t('plugins.settings.technical')} ({diagnostics.length})</summary><pre className="mt-2 whitespace-pre-wrap">{diagnostics.join('\n')}</pre></details>}
      {loading&&items.length===0?<Loader2 className="mx-auto h-5 w-5 animate-spin"/>:filtered.length===0?<p className="py-8 text-center text-sm opacity-65">{t('plugins.settings.empty')}</p>:<div className="divide-y overflow-hidden rounded-md border" style={{borderColor:'var(--color-border)'}}>{filtered.map(item=>{const key=keyOf(item);const mcpTarget=item.kind==='mcp'?item:item.children.find(child=>child.kind==='mcp');return <article key={key} className="flex min-w-0 flex-wrap items-center gap-2 px-2 py-2" style={{background:'var(--color-bg-secondary)'}}><PluginIcon kind={item.kind} iconUrl={item.iconUrl} name={label(item)}/>{item.kind==='plugin'?<button type="button" className="min-w-0 flex-1 truncate text-left" onClick={()=>setDetailsOwner(item.id)} title={label(item)}><span className="block truncate text-sm font-medium">{label(item)}{item.version&&<span className="ml-1 text-xs font-normal opacity-55">v{item.version}</span>}</span><span className="block truncate text-[11px] opacity-60">{item.categories.map(category=>t(`plugins.marketplace.kind.${category}`)).join(' · ')} · {t(`plugins.marketplace.origin.${item.origin}`)} · {stateLabel(item.status)}</span></button>:<div className="min-w-0 flex-1 truncate"><span className="block truncate text-sm font-medium">{label(item)}</span><span className="block truncate text-[11px] opacity-60">{item.categories.map(category=>t(`plugins.marketplace.kind.${category}`)).join(' · ')} · {t(`plugins.marketplace.origin.${item.origin}`)} · {stateLabel(item.status)}</span></div>}<div className="flex shrink-0 items-center gap-0.5">{item.kind==='plugin'&&<button type="button" className={iconButton} onClick={()=>setDetailsOwner(item.id)} title={t('settings.plugins')} aria-label={`${label(item)}: ${t('settings.plugins')}`}><Settings2 size={16}/></button>}{mcpTarget&&mcpTarget.enabled&&mcpTarget.status!=='connected'&&<button type="button" className={iconButton} disabled={loading||pending!==null} onClick={()=>void connectMcp(mcpTarget)} title={t('mcp.quickStart')} aria-label={`${label(item)}: ${t('mcp.quickStart')}`}>{pending===keyOf(mcpTarget)?<Loader2 size={16} className="animate-spin"/>:<PlugZap size={16}/>}</button>}{hasOpenablePage(item)&&<button type="button" className={iconButton} onClick={()=>openPluginPage(item)} disabled={!item.enabled} title={translateCurrent('ui.text.f26b74ea65c7')} aria-label={translateCurrent('ui.text.f26b74ea65c7')}><ExternalLink size={15}/></button>}{item.source&&<button type="button" className={iconButton} onClick={()=>void copyPath(item.source!)} title={t('plugins.settings.copyPath')} aria-label={t('plugins.settings.copyPath')}><Copy size={15}/></button>}<button type="button" className={iconButton} role="switch" aria-checked={item.enabled} aria-label={`${label(item)}: ${t(item.enabled?'common.enabled':'common.disabled')}`} disabled={loading||!item.toggleSupported||pending!==null} onClick={()=>void toggle(item)} title={t(item.enabled?'common.enabled':'common.disabled')}>{pending===key?<Loader2 size={16} className="animate-spin"/>:<Power size={16} style={{color:item.enabled?'var(--color-success)':'var(--color-text-tertiary)'}}/>}</button>{item.children.length>0&&<button type="button" className={iconButton} aria-expanded={expanded.has(key)} onClick={()=>setExpanded(current=>{const next=new Set(current);next.has(key)?next.delete(key):next.add(key);return next;})} title={t('plugins.settings.components')} aria-label={`${label(item)}: ${t('plugins.settings.components')}`}><ChevronDown size={15} className={expanded.has(key)?'rotate-180':''}/></button>}{item.manageSupported&&<button type="button" className={iconButton} disabled={pending!==null||loading} onClick={()=>setRemoveTarget(item)} title={t('plugins.settings.uninstall')} aria-label={`${label(item)}: ${t('plugins.settings.uninstall')}`}><Trash2 size={15}/></button>}</div>{expanded.has(key)&&item.children.length>0&&<div className="basis-full pl-12 text-xs opacity-70">{item.children.map(child=><div key={keyOf(child)} className="py-1">{child.name} · {t(`plugins.marketplace.kind.${child.kind}`)}</div>)}</div>}</article>})}</div>}</>}
    <details className="rounded-md border p-2" style={{borderColor:'var(--color-border)'}}><summary className="cursor-pointer text-xs opacity-70">{t('plugins.settings.advanced')}</summary><div className="mt-3 space-y-3"><PluginSourcePolicy/><details className="rounded-md border p-2"><summary className="cursor-pointer text-xs">{t('plugins.settings.mcpAdvanced')}</summary><div className="mt-3"><McpConnectionsPanel/></div></details></div></details>
    {removeTarget&&<PluginRemoveDialog pluginName={removeTarget.name} busy={pending===keyOf(removeTarget)} onCancel={()=>setRemoveTarget(null)} onConfirm={choice=>void uninstall(choice)}/>}
  </div>;
}
