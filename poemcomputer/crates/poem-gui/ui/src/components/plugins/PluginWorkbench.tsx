import {listen} from '@tauri-apps/api/event';
import {sameWorkspace} from '../../stores/usePluginWorkspaceStore';
import {PluginResourceUsagePanel} from './PluginResourceUsagePanel';
import {PluginContributionManager} from './PluginContributionManager';
import {PluginPermissionEditor} from './PluginPermissionEditor';
import {syncPluginSession} from '../../utils/pluginSession';
import { translateCurrent, localizedLabels, useI18n as useLocaleRefresh } from "../../i18n";
import {invoke} from '@tauri-apps/api/core';
import {type ReactNode,useCallback,useEffect,useRef,useState} from 'react';
import {pluginHost} from '../../utils/pluginHost';
import {loadPluginCatalog,toggleExtension,type InstalledExtension} from '../../utils/pluginCatalog';
import {useUIStore,type SettingsTab} from '../../stores/useUIStore';
import {useConfigStore} from '../../stores/useConfigStore';
import {usePanelStore} from '../../stores/usePanelStore';
import {ConversationView} from '../conversation/ConversationView';
import {InputComposer} from '../input/InputComposer';
import {WorkspaceTabs} from '../layout/WorkspaceTabs';
import {PluginFrame,type PluginPagesHandler} from './PluginFrame';
import {PluginWorkspaceScope} from '../../utils/pluginWorkspaceScope';
import {formatInvokeError} from '../../utils/errors';
const settingTabs:Array<[SettingsTab,string]>=localizedLabels([['general',"ui.text.835b700e028c"],['appearance',"ui.text.86a63f23a076"],['api','API'],['language',"ui.text.9f6fee1aba17"],['plugins',"ui.text.e806fbbe8ec6"],['permissions',"ui.text.978cbca6265d"],['security',"ui.text.afb63a620bdc"],['agents','Agent'],['prompts',"ui.text.4b47dbae97ba"],['memory',"ui.text.7a6335b379b9"],['cache',"ui.text.a3434acddb75"],['usage',"ui.text.42723e8b498c"]]);
type Tab='page'|'chat'|'extensions'|'settings'|'tools'|'permissions'|'content'|'resources';
interface WorkbenchToolDefinition {name:string;title?:string;description?:string;input_schema?:Record<string,unknown>;output_schema?:Record<string,unknown>}
export function PluginWorkbench({pluginId,title,onClose,children,chatWorkspace}:{pluginId:string;title:string;onClose:()=>void;children:ReactNode;chatWorkspace?:ReactNode}) {
  useLocaleRefresh();
 const [tab,setTab]=useState<Tab>('page'),[items,setItems]=useState<InstalledExtension[]>([]),[result,setResult]=useState(''),[busy,setBusy]=useState(false),[input,setInput]=useState('{}'),[tool,setTool]=useState(''),[sessionId,setSessionId]=useState(''),[source,setSource]=useState(''),[installKind,setInstallKind]=useState('plugin'),[installId,setInstallId]=useState('');
 const [pages,setPages]=useState<Array<{id:string;title:string;html:string}>>([]),[activePage,setActivePage]=useState('');
 const [toolDefinitions,setToolDefinitions]=useState<WorkbenchToolDefinition[]>([]);
 const workspace=useConfigStore(state=>state.config?.working_directory);
 const scopeKey=JSON.stringify([pluginId,workspace||'']);
 const scope=useRef(new PluginWorkspaceScope(scopeKey));scope.current.sync(scopeKey);
 const isCurrent=(token:ReturnType<PluginWorkspaceScope['capture']>)=>scope.current.isCurrent(token,JSON.stringify([pluginId,useConfigStore.getState().config?.working_directory||'']));
 const pagesRevision=useRef(0),pagesBlocked=useRef(false);
 const pagesRef=useRef(pages);pagesRef.current=pages;
 const onPages=useCallback<PluginPagesHandler>((method,params,validated,assertActive)=>{
  const operation=++pagesRevision.current;pagesBlocked.current=false;
  const token=scope.current.capture();const checkpoint=()=>{assertActive?.();if(!isCurrent(token)||operation!==pagesRevision.current)throw new Error('Plugin pages changed during view restoration');};
  const current=pagesRef.current;
  if(method==='pages.list'){const restored=Array.isArray(validated)?validated as typeof current:current;pagesRef.current=restored;setPages(restored);setActivePage(id=>restored.some(page=>page.id===id)?id:'');return restored.map(({id,title})=>({id,title}));}
  const id=String(params.id||'');
  if((method==='pages.create'||method==='pages.open')&&!current.some(item=>item.id===id)&&current.length>=16){
   return invoke<Array<{id:string;title:string;html:string}>>('load_plugin_saved_pages',{pluginId}).then(saved=>{
    checkpoint();const page=saved.find(item=>item.id===id);pagesRef.current=saved;setPages(saved);
    setActivePage(value=>saved.some(item=>item.id===value)?value:'');
    if(!page)throw new Error('Plugin page is no longer saved; reload the page list');
    setActivePage(id);setTab('page');return method==='pages.create'?{id:page.id,title:page.title}:{id};
   });
  }
  if(method==='pages.create'){
   const page=validated as {id:string;title:string;html:string};
   const next=[...current.filter(item=>item.id!==id),page];pagesRef.current=next;setPages(next);setActivePage(id);setTab('page');return {id:page.id,title:page.title};
  }
  if(method==='pages.remove'){const next=current.filter(item=>item.id!==id);pagesRef.current=next;setPages(next);setActivePage(value=>value===id?'':value);return null;}
  if(!current.some(item=>item.id===id)){if(method==='pages.open'&&validated&&typeof validated==='object'&&'html' in validated){const page=validated as {id:string;title:string;html:string};const next=[...current,page];pagesRef.current=next;setPages(next);setActivePage(id);setTab('page');return {id};}throw new Error('Plugin page does not exist');}
  if(method==='pages.open'){if(validated&&typeof validated==='object'&&'html' in validated){const page=validated as {id:string;title:string;html:string};const next=current.map(item=>item.id===id?page:item);pagesRef.current=next;setPages(next);}setActivePage(id);setTab('page');return {id};}
  throw new Error('Unknown page operation');
 },[pluginId,workspace]);
 const request=useRef<object|null>(null),generation=useRef(0);
 const api=pluginHost(pluginId);
 useEffect(()=>{
  const owner=scope.current;owner.mount();const token=owner.capture();let active=true;
  const clear=()=>{++pagesRevision.current;pagesRef.current=[];setPages([]);setActivePage('');};
  const load=()=>{
   if(pagesBlocked.current||!active||!isCurrent(token))return;
   const revision=++pagesRevision.current;
   void invoke<Array<{id:string;title:string;html:string}>>('load_plugin_saved_pages',{pluginId}).then(saved=>{
    if(active&&isCurrent(token)&&!pagesBlocked.current&&revision===pagesRevision.current){pagesRef.current=saved;setPages(saved);setActivePage(id=>saved.some(page=>page.id===id)?id:'');}
   }).catch(error=>{if(active&&isCurrent(token)&&revision===pagesRevision.current)setResult(formatInvokeError(error));});
  };
  request.current=null;setBusy(false);setItems([]);pagesBlocked.current=false;clear();load();
  const matches=(payload:{pluginId?:string;workspace?:string})=>(!payload.pluginId||payload.pluginId==='*'||payload.pluginId===pluginId)&&(!payload.workspace||sameWorkspace(payload.workspace,workspace||''));
  const cleared=(payload:{pluginId?:string;workspace?:string;selectedKinds?:string[]})=>{if(active&&isCurrent(token)&&matches(payload)&&(!payload.selectedKinds||payload.selectedKinds.includes('pages')))clear();};
  const localClear=(event:Event)=>cleared((event as CustomEvent).detail||{});
  window.addEventListener('poem-plugin-contributions-cleared',localClear);
  const stops=[
   listen<{pluginId:string;workspace:string}>('plugin-pages-changed',event=>{if(matches(event.payload))load();}),
   listen<{pluginId:string;workspace:string;selectedKinds?:string[]}>('plugin-contributions-cleared',event=>cleared(event.payload)),
   listen<{pluginId:string;revoked?:boolean}>('plugin-host-grants-changed',event=>{if(active&&isCurrent(token)&&matches(event.payload)){pagesBlocked.current=event.payload.revoked!==false;if(pagesBlocked.current)clear();else load();}}),
  ];
  return()=>{active=false;owner.unmount();++pagesRevision.current;window.removeEventListener('poem-plugin-contributions-cleared',localClear);for(const stop of stops)void stop.then(unlisten=>unlisten()).catch(()=>{});};
 },[pluginId,workspace]);
 const refresh=useCallback(async()=>{
  const token=scope.current.capture(),revision=++generation.current;
  try{const catalog=await loadPluginCatalog();if(isCurrent(token)&&revision===generation.current)setItems(catalog.items);}
  catch(error){if(isCurrent(token)&&revision===generation.current)setResult(formatInvokeError(error));}
 },[pluginId,workspace]);
 useEffect(()=>{setTab('page');setResult('');setToolDefinitions([]);setTool('');void refresh();const changed=()=>{void refresh();};window.addEventListener('poem-plugin-catalog-changed',changed);return()=>{++generation.current;window.removeEventListener('poem-plugin-catalog-changed',changed);};},[refresh,workspace]);
 const run=async(action:()=>Promise<unknown>)=>{
  if(request.current)return;const token=scope.current.capture();if(!isCurrent(token))return;
  const owner={};request.current=owner;setBusy(true);
  try{const value=await action();if(isCurrent(token)){setResult(typeof value==='string'?value:JSON.stringify(value,null,2)||translateCurrent("ui.text.99ddd128a7cd"));await refresh();}}
  catch(error){if(isCurrent(token))setResult(formatInvokeError(error));}
  finally{if(request.current===owner){request.current=null;if(isCurrent(token)){setBusy(false);void refresh();}}}
 };
 const onChat=useCallback(()=>{setTab('chat');const id=usePanelStore.getState().getActivePanel()?.sessionId;if(id)void syncPluginSession(id).catch(()=>{});},[]);
 const loadTools=()=>run(async()=>{const token=scope.current.capture();const definitions=await api.request<WorkbenchToolDefinition[]>('tools.list');if(isCurrent(token))setToolDefinitions(definitions);return definitions;});
 const selectedTool=toolDefinitions.find(definition=>definition.name===tool);
 const customSettingsTab=items.find(item=>item.id===pluginId&&item.kind==='plugin'&&item.ui?.settingsTab&&typeof item.ui.settingsTab==='object')?.ui?.settingsTab as {id?:unknown}|undefined;
 const createChat=async()=>{const token=scope.current.capture();const id=await usePanelStore.getState().createSessionAndBindPanel(translateCurrent("ui.text.202699df9094", { p0: title }),workspace);if(isCurrent(token)){setSessionId(id);setTab('chat');}return{id};};
 const chooseSource=async(directory:boolean)=>{
  const token=scope.current.capture();const path=await invoke<string|null>('select_plugin_source',{directory,...(!directory?{kind:installKind}:{})});
  if(path&&isCurrent(token))setSource(path);return path;
 };
 const remove=(item:InstalledExtension)=>run(async()=>{const result=await invoke('manage_extension_component',{kind:item.kind,id:item.id});window.dispatchEvent(new Event('poem-plugin-catalog-changed'));return result;});
 const shell={borderColor:'var(--color-border)',background:'var(--color-bg-secondary)',color:'var(--color-text-primary)'};
 return <section className="flex min-h-0 flex-1 flex-col" data-plugin-workbench={pluginId}>
  <header className="flex shrink-0 flex-wrap items-center gap-2 border-b p-3" style={shell}><strong className="mr-3 text-sm">{title}</strong>{([['page',translateCurrent("ui.text.452c7b10d57a")],['chat',translateCurrent("ui.text.f7d84946fc7c")]] as Array<['page'|'chat',string]>).map(([id,label])=><button key={id} type="button" onClick={()=>id==='chat'?onChat():setTab('page')} aria-pressed={tab===id} className="rounded-lg px-3 py-1.5 text-xs" style={{background:tab===id?'var(--color-accent)':'transparent',color:tab===id?'white':'inherit'}}>{label}</button>)}<button type="button" className="rounded-lg px-3 py-1.5 text-xs" onClick={()=>useUIStore.getState().openSettings(typeof customSettingsTab?.id==='string'?customSettingsTab.id:'plugins')}>{translateCurrent('settings.plugins')}</button><button className="ml-auto rounded px-3 py-1 text-xs" onClick={onClose}>{translateCurrent("ui.text.374825ec01dd")}</button></header>
  {tab==='page'&&pages.length>0&&<nav aria-label="插件子页面" className="flex shrink-0 flex-wrap gap-2 border-b p-2 text-xs" style={shell}><button aria-pressed={!activePage} className="rounded border px-3 py-2" onClick={()=>setActivePage('')}>插件首页</button>{pages.map(page=><button key={page.id} aria-pressed={activePage===page.id} className="rounded border px-3 py-2" onClick={()=>setActivePage(page.id)}>{page.title}</button>)}</nav>}
  <div className={tab==='page'&&!activePage?'flex min-h-0 flex-1 flex-col':'hidden'} aria-hidden={tab!=='page'||!!activePage}><PluginFrame pluginId={pluginId} onChat={onChat} onPages={onPages}>{children}</PluginFrame></div>
  {pages.map(page=><div key={page.id} className={tab==='page'&&activePage===page.id?'flex min-h-0 flex-1 flex-col':'hidden'} aria-hidden={tab!=='page'||activePage!==page.id}><PluginFrame pluginId={pluginId} sourceHtml={page.html} onChat={onChat} onPages={onPages}/></div>)}
  {tab==='page'?null:tab==='chat'?<div className="flex min-h-0 flex-1 flex-col"><div className="flex items-center justify-between px-4 py-2 text-xs"><span>{translateCurrent("ui.text.67a633ab81b9")}</span><button type="button" disabled={busy} onClick={()=>void run(createChat)}>{translateCurrent("ui.text.8fbcfcd39030")}</button></div><>{chatWorkspace || <><WorkspaceTabs/><ConversationView className="min-h-0 flex-1"/><InputComposer/></>}</></div>:<div className="min-h-0 flex-1 overflow-y-auto p-5 text-sm">
   {tab==='permissions'&&<PluginPermissionEditor pluginId={pluginId}/>}
   {tab==='settings'&&<><h2 className="text-lg font-semibold">{translateCurrent("ui.text.66f84b4c1696")}</h2><div className="my-4 flex flex-wrap gap-2">{settingTabs.map(([id,label])=><button key={id} className="rounded-lg border px-4 py-2" style={shell} onClick={()=>useUIStore.getState().openSettings(id)}>{label}</button>)}</div><p className="mb-3 text-xs opacity-70">{translateCurrent("ui.text.6b114864f01d")}</p><button disabled={busy} className="mr-3 rounded border px-4 py-2" onClick={()=>void run(()=>api.request('settings.read'))}>{translateCurrent("ui.text.7827941635a2")}</button><textarea aria-label={translateCurrent("ui.text.f941bdb3c9ec")} className="themed-input my-4 block min-h-36 w-full rounded-xl border p-3 font-mono text-xs" value={input} onChange={e=>setInput(e.target.value)}/><button disabled={busy} className="rounded border px-4 py-2" onClick={()=>void run(async()=>{const updates=JSON.parse(input);const response=await api.request('settings.patch',{updates,scope:'workspace'});await useConfigStore.getState().loadConfig();return response;})}>{translateCurrent("ui.text.74d8c040c872")}</button></>}
   {tab==='extensions'&&<><h2 className="text-lg font-semibold">{translateCurrent("ui.text.5543b875da4d")}</h2><div className="my-4 flex flex-wrap gap-2"><select aria-label={translateCurrent("ui.text.93c022cab54a")} value={installKind} onChange={e=>setInstallKind(e.target.value)} className="themed-input rounded border px-2"><option value="plugin">{translateCurrent("ui.text.b6407f859a95")}</option><option value="skill">Skill</option><option value="mcp">MCP JSON</option></select>{installKind!=='plugin'&&<input aria-label={translateCurrent("ui.text.8a5e4f6cbd87")} value={installId} onChange={e=>setInstallId(e.target.value)} placeholder={translateCurrent("ui.text.47600decf800")} className="themed-input rounded border px-2"/>}<input className="themed-input min-w-48 flex-1 rounded border px-3 py-2 text-xs" aria-label={translateCurrent("ui.text.cc6ba07ddf05")} value={source} onChange={e=>setSource(e.target.value)} placeholder={translateCurrent("ui.text.65510eab9f0e")}/><button disabled={busy} onClick={()=>void run(()=>chooseSource(false))}>{translateCurrent("ui.text.822fb37dba29")}</button><button disabled={busy} onClick={()=>void run(()=>chooseSource(true))}>{translateCurrent("ui.text.e5fe24ca742f")}</button><button disabled={busy||!source.trim()} onClick={()=>void run(async()=>{const response=await invoke('install_extension_component',{kind:installKind,source,id:installId});window.dispatchEvent(new Event('poem-plugin-catalog-changed'));return response;})}>{translateCurrent("ui.text.e8f88f51ccb0")}</button></div>{items.map(item=><article key={`${item.kind}:${item.id}`} className="my-3 rounded-xl border p-4" style={shell}><div className="flex flex-wrap items-center gap-3"><strong className="mr-auto">{item.name}</strong>{item.toggleSupported&&<button disabled={busy} onClick={()=>void run(()=>toggleExtension(item))}>{item.enabled?translateCurrent("ui.text.7df5c456c765"):translateCurrent("ui.text.f4f0ead1116b")}</button>}{(item.manageSupported||item.origin==='third_party'&&item.toggleSupported&&item.kind!=='plugin')&&<button disabled={busy} onClick={()=>void remove(item)}>{translateCurrent("ui.text.3d50e2ac3742")}</button>}{item.kind==='skill'&&<button disabled={busy} onClick={()=>void run(()=>invoke('load_extension_skill',{skillId:item.runtimeId}))}>{translateCurrent("ui.text.066ba761c0d4")}</button>}{item.kind==='mcp'&&<button disabled={busy} onClick={()=>void run(async()=>{const response=await invoke('connect_mcp_server',{serverId:item.runtimeId,expectedWorkspace:workspace??''});window.dispatchEvent(new Event('poem-plugin-catalog-changed'));return response;})}>{translateCurrent("ui.text.ee14a1b12d01")}</button>}{item.kind==='mcp'&&<button disabled={busy} onClick={()=>void run(()=>invoke('disconnect_mcp_server',{serverId:item.runtimeId,expectedWorkspace:workspace??''}))}>{translateCurrent("ui.text.a33f3804768e")}</button>}</div><p className="mt-2 text-xs opacity-60">{item.description}</p>{item.children.map(child=><p key={`${child.kind}:${child.id}`} className="mt-2 text-xs">{child.kind} · {child.name}{child.kind==='skill'&&<button disabled={busy} className="ml-3" onClick={()=>void run(()=>invoke('load_extension_skill',{skillId:child.runtimeId}))}>{translateCurrent("ui.text.2d47e1cb99c1")}</button>}{child.kind==='mcp'&&<button disabled={busy} className="ml-3" onClick={()=>void run(()=>invoke('connect_mcp_server',{serverId:child.runtimeId,expectedWorkspace:workspace??''}))}>{translateCurrent("ui.text.ee14a1b12d01")}</button>}</p>)}</article>)}</>}
   {tab==='resources'&&<PluginResourceUsagePanel/>}
   {tab==='content'&&<PluginContributionManager pluginId={pluginId}/>}
   {tab==='tools'&&<><h2 className="text-lg font-semibold">{translateCurrent("ui.text.8c0c2a0efb58")}</h2><p className="my-3 text-xs opacity-70">{translateCurrent("ui.text.e1ff9e40e2ab")}</p><button disabled={busy} onClick={()=>void loadTools()}>{translateCurrent("ui.text.f02adf577104")}</button><input aria-label={translateCurrent("ui.text.2ed06f718d39")} className="themed-input my-3 block w-full rounded border p-3 text-xs" value={sessionId} onChange={e=>setSessionId(e.target.value)} placeholder={translateCurrent("ui.text.9450512bf04b")}/><select aria-label="已发现工具" disabled={busy||!toolDefinitions.length} className="themed-input my-3 block w-full rounded border p-3 text-xs" value={selectedTool?.name||''} onChange={e=>setTool(e.target.value)}><option value="">选择工具（标题 / ID）</option>{toolDefinitions.map(definition=><option key={definition.name} value={definition.name}>{definition.title?`${definition.title} · ${definition.name}`:definition.name}</option>)}</select>{selectedTool?.output_schema&&<details className="my-3 text-xs"><summary>输出结构</summary><pre className="max-h-64 overflow-auto whitespace-pre-wrap">{JSON.stringify(selectedTool.output_schema,null,2)}</pre></details>}<input aria-label={translateCurrent("ui.text.c734a04d5704")} className="themed-input my-3 block w-full rounded border p-3 text-xs" value={tool} onChange={e=>setTool(e.target.value)} placeholder={translateCurrent("ui.text.c734a04d5704")}/><textarea aria-label={translateCurrent("ui.text.bed843fb57d1")} className="themed-input my-3 block min-h-36 w-full rounded border p-3 font-mono text-xs" value={input} onChange={e=>setInput(e.target.value)}/><button disabled={busy||!sessionId||!tool} onClick={()=>void run(()=>api.request('tools.call',{sessionId,name:tool,input:JSON.parse(input)}))}>{translateCurrent("ui.text.1c31ae359a79")}</button></>}
   {result&&<details open className="my-5 rounded-xl border p-4" style={shell}><summary>{translateCurrent("ui.text.4347dbc9b646")}{busy?translateCurrent("ui.text.71ccc1b85856"):''}</summary><pre role="status" className="mt-3 max-h-96 overflow-auto whitespace-pre-wrap break-all text-xs">{result}</pre></details>}
  </div>}
 </section>;
}

