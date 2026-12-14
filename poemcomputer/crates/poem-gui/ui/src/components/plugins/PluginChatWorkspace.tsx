import {PluginRevocations} from '../../utils/pluginRevocations';
import {useEffect,useState,useCallback,useRef} from 'react';
import {invoke} from '@tauri-apps/api/core';
import {listen} from '@tauri-apps/api/event';
import {loadPluginCatalog} from '../../utils/pluginCatalog';
import {pluginHost} from '../../utils/pluginHost';
import {applyPluginWorkspaceResult} from '../../utils/pluginWorkspace';
import {sameWorkspace} from '../../stores/usePluginWorkspaceStore';
import {useConfigStore} from '../../stores/useConfigStore';
import {useUIStore} from '../../stores/useUIStore';
import {PluginFrame} from './PluginFrame';
import type {ResourceSelection} from '../../utils/resourceLinks';
import {loadPluginChatContributions,type ChatContributionEntry as Entry,type ChatContributions as Contributions,type ChatContributionFailure} from '../../utils/pluginChatContributions';
import {useI18n} from '../../i18n';
const noop=()=>{};
export function PluginChatCards({sessionId}:{sessionId:string}){
 const {t}=useI18n();
 const workspace=useConfigStore(s=>s.config?.working_directory||'');
 const [items,setItems]=useState<Contributions[]>([]),[busy,setBusy]=useState(false);
 const [unavailable,setUnavailable]=useState<ChatContributionFailure[]>([]);
 const identity=useRef({sessionId,workspace,active:true});
 if(identity.current.sessionId!==sessionId||identity.current.workspace!==workspace)identity.current={sessionId,workspace,active:true};
 const displayed=useRef(identity.current),request=useRef<object|null>(null);
 const blocked=useRef(new PluginRevocations());
 const blockedWorkspace=useRef(workspace);
 if(blockedWorkspace.current!==workspace){blockedWorkspace.current=workspace;blocked.current.reset();}
 const current=(owner:typeof identity.current)=>owner.active&&identity.current===owner&&sameWorkspace(owner.workspace,useConfigStore.getState().config?.working_directory||'');
 useEffect(()=>{
  const owner=identity.current;owner.active=true;
  let live=true,sequence=0;setItems([]);setUnavailable([]);request.current=null;setBusy(false);
  const refresh=async()=>{
   const token=++sequence;
   try{
    const catalog=await loadPluginCatalog();
    if(!live||!current(owner)||sequence!==token)return;
    const results=await loadPluginChatContributions(catalog.items.filter(p=>p.kind==='plugin'&&p.enabled).map(p=>p.id),sessionId,workspace,()=>live&&current(owner)&&sequence===token,id=>blocked.current.isBlocked(id));
    if(live&&current(owner)&&sequence===token){displayed.current=owner;setItems(results.items);setUnavailable(results.unavailable);}
  }catch(error){if(live&&current(owner)&&sequence===token){displayed.current=owner;setItems([]);setUnavailable([{pluginId:'catalog',method:'list_plugin_catalog',code:'plugin.catalog_unavailable',message:String(error)}]);console.warn('[plugin-chat-workspace]',error);}}
  };
  if(sessionId)void refresh();
  const changed=()=>{if(sessionId)void refresh();};
  const events=['poem-plugin-chat-workspace-changed','poem-plugin-catalog-changed','poem-plugin-host-grants-changed','poem-plugin-contributions-cleared'];
  events.forEach(e=>window.addEventListener(e,changed));
  const stop=listen('plugin-chat-workspace-changed',changed);
  const invalidate=(pluginId?:string)=>{
   if(!live||!current(owner))return;
   ++sequence;request.current=null;setBusy(false);
   setItems(previous=>pluginId&&pluginId!=='*'?previous.filter(item=>item.pluginId!==pluginId):[]);
   setUnavailable(previous=>pluginId&&pluginId!=='*'?previous.filter(item=>item.pluginId!==pluginId):[]);
  };
  const stopGrants=listen<{pluginId:string;revoked?:boolean}>('plugin-host-grants-changed',event=>{
   if(!live||!current(owner))return;
   if(event.payload.revoked!==false){blocked.current.revoke(event.payload.pluginId);invalidate(event.payload.pluginId);}
   else blocked.current.allow(event.payload.pluginId);
   changed();
  });
  const stopClear=listen<{pluginId:string}>('plugin-contributions-cleared',event=>{invalidate(event.payload.pluginId);changed();});
  const stopSource=listen('plugin-source-policy-changed',()=>{invalidate();changed();});
  return()=>{owner.active=false;live=false;++sequence;events.forEach(e=>window.removeEventListener(e,changed));void stop.then(fn=>fn()).catch(()=>{});void stopGrants.then(fn=>fn()).catch(()=>{});void stopClear.then(fn=>fn()).catch(()=>{});void stopSource.then(fn=>fn()).catch(()=>{});};
 },[sessionId,workspace]);
 const run=async(pluginId:string,method:string,params:Record<string,unknown>)=>{
  const owner=identity.current;if(request.current||!current(owner)||owner.sessionId!==sessionId||!sameWorkspace(owner.workspace,workspace)||blocked.current.isBlocked(pluginId))return;
  const operation={};request.current=operation;setBusy(true);
  const checkpoint=()=>{if(!current(owner)||request.current!==operation||blocked.current.isBlocked(pluginId))throw new Error('Plugin card operation is no longer authorized');};
  try{const result=await pluginHost(pluginId).request(method,{...params,sessionId});if(current(owner)&&request.current===operation)await applyPluginWorkspaceResult(pluginId,method,{...params,sessionId},result,checkpoint);}
  catch(error){if(current(owner)&&request.current===operation)useUIStore.getState().addToast({type:'error',message:String(error)});}
  finally{if(request.current===operation){request.current=null;if(current(owner))setBusy(false);}}
 };
 if(displayed.current!==identity.current||(!items.some(item=>item.cards.length||item.panels.length)&&!unavailable.length))return null;
 const failureText=unavailable.map(item=>`${item.pluginId}：接口 ${item.method}，错误码 ${item.code}，${item.message}`).join('；');
 return <section aria-label="插件内容" className="my-3 space-y-3">
  {unavailable.length>0&&<p role="status" className="text-xs text-amber-500" title={failureText}>{t('plugins.workspace.chatRestoreUnavailable')} {failureText}</p>}
  {items.map(item=><div key={item.pluginId} className="space-y-2">
   <div className="text-xs opacity-60">插件 · {item.pluginId}</div>
   {item.cards.map(card=><article key={card.id} className={`rounded-xl border border-[var(--color-border)] bg-[var(--color-bg-secondary)] p-4 ${card.panelId?'cursor-pointer':''}`} onClick={event=>{if(card.panelId&&!busy&&item.panels.some(p=>p.id===card.panelId)&&!(event.target as HTMLElement).closest('button,a,input,textarea,select'))void run(item.pluginId,'workspace.panels.open',{id:card.panelId});}}>
    <div className="flex items-center gap-2"><h3 className="flex-1 font-medium">{card.title}</h3><button disabled={busy} title="复制 Markdown" aria-label="复制卡片 Markdown" onClick={()=>{void navigator.clipboard.writeText(`## ${card.title}\n\n${card.body||''}`).catch(error=>useUIStore.getState().addToast({type:'error',message:String(error)}));}}>复制</button><button disabled={busy} aria-label="删除卡片" onClick={()=>void run(item.pluginId,'chat.cards.remove',{id:card.id})}>×</button></div>
    {card.html?<div className="mt-2 flex h-64 min-h-0 flex-col overflow-hidden rounded-lg"><PluginFrame pluginId={item.pluginId} sourceHtml={card.html} expectedRevision={item.revision} sessionId={sessionId} placement="chat-card" onChat={noop}/></div>:<p className="mt-2 whitespace-pre-wrap break-words text-sm">{card.body}</p>}
    {card.panelId&&<button disabled={busy||!item.panels.some(p=>p.id===card.panelId)} className="mt-3 rounded-lg border border-[var(--color-border)] px-3 py-2 text-sm" onClick={()=>void run(item.pluginId,'workspace.panels.open',{id:card.panelId})}>在右侧打开 →</button>}
   </article>)}
   {item.panels.length>0&&<div className="flex flex-wrap gap-2" aria-label="插件面板">{item.panels.map(panel=><div key={panel.id} className="flex items-center rounded-lg border border-[var(--color-border)] text-xs"><button disabled={busy} className="px-3 py-2" onClick={()=>void run(item.pluginId,'workspace.panels.open',{id:panel.id})}>{panel.title} ↗</button><button disabled={busy} className="px-2 py-2 opacity-60" aria-label={`重命名 ${panel.title}`} onClick={()=>{const title=window.prompt('面板名称',panel.title)?.trim();if(title)void run(item.pluginId,'workspace.panels.rename',{id:panel.id,title});}}>重命名</button><button disabled={busy} className="px-2 py-2 opacity-60" aria-label={`删除 ${panel.title}`} onClick={()=>void run(item.pluginId,'workspace.panels.remove',{id:panel.id})}>×</button></div>)}</div>}
  </div>)}
 </section>;
}
export function PluginSidebarPanel({resource}:{resource:ResourceSelection}){
 const workspace=useConfigStore(s=>s.config?.working_directory||'');
 const identity=JSON.stringify([workspace,resource.id,resource.ownerPluginId,resource.pluginPanelId,resource.pluginPageId,resource.sessionId,resource.revision,resource.pluginOpenToken]);
 return <PluginSidebarPanelContent key={identity} resource={resource} workspace={workspace}/>;
}
function PluginSidebarPanelContent({resource,workspace}:{resource:ResourceSelection;workspace:string}){
 const [page,setPage]=useState<{html:string;title:string}|null>(null),[error,setError]=useState(''),[version,setVersion]=useState(0);
 const revoked=useRef(false),sequence=useRef(0),lastOpen=useRef(resource.pluginOpenToken);
 const mounted=useRef(true);
 const currentWorkspace=()=>mounted.current&&sameWorkspace(workspace,useConfigStore.getState().config?.working_directory||'');
 useEffect(()=>{mounted.current=true;return()=>{mounted.current=false;++sequence.current;};},[]);
 // A fresh, authorized open from the trusted broker can reopen an existing tab.
 if(lastOpen.current!==resource.pluginOpenToken){lastOpen.current=resource.pluginOpenToken;revoked.current=false;}
 const refresh=useCallback(()=>{if(!revoked.current)setVersion(v=>v+1);},[]);
 const retry=async()=>{
  if(!currentWorkspace())return;
  const token=++sequence.current;
  try{
   if(revoked.current&&resource.ownerPluginId){
    const method=resource.pluginPageId?'pages.open':'workspace.panels.open';
    await pluginHost(resource.ownerPluginId).request(method,{sessionId:resource.sessionId,id:resource.pluginPageId||resource.pluginPanelId});
   }
   if(currentWorkspace()&&sequence.current===token){revoked.current=false;setError('');setVersion(v=>v+1);}
  }catch(reason){if(currentWorkspace()&&sequence.current===token)setError(String(reason));}
 };
 useEffect(()=>{
  let live=true;const token=++sequence.current;
  if(revoked.current)return;
  setError('');setPage(null);
  if(!resource.ownerPluginId||(!resource.pluginPanelId&&!resource.pluginPageId))return;
  const load=resource.pluginPageId?Promise.all([pluginHost(resource.ownerPluginId).describe(),invoke<Entry[]>('load_plugin_saved_pages',{pluginId:resource.ownerPluginId})]).then(([description,pages])=>({...description,panels:pages})):invoke<Contributions>('load_plugin_chat_workspace',{pluginId:resource.ownerPluginId,sessionId:resource.sessionId});
  void load.then(result=>{
   if(live&&currentWorkspace()&&sequence.current===token&&!revoked.current){
    if(!sameWorkspace(result.workspace,workspace)||result.revision!==resource.revision)throw new Error('插件或工作区已改变，请重新打开面板');
    const panel=result.panels.find(p=>p.id===(resource.pluginPanelId||resource.pluginPageId));
    if(!panel?.html)throw new Error('插件面板已删除');
    setPage({html:panel.html,title:panel.title});
    window.dispatchEvent(new CustomEvent('poem-plugin-panel-title',{detail:{id:resource.id,title:panel.title}}));
   }
  }).catch(reason=>{if(live&&currentWorkspace()&&sequence.current===token&&!revoked.current){setPage(null);setError(String(reason));}});
  window.addEventListener('poem-plugin-catalog-changed',refresh);window.addEventListener('poem-plugin-host-grants-changed',refresh);
  const stop=listen<{pluginId:string;sessionId:string}>('plugin-chat-workspace-changed',event=>{if(event.payload.pluginId===resource.ownerPluginId&&event.payload.sessionId===resource.sessionId)refresh();});
  const revoke=(message='插件权限已改变，重新加载需要再次授权')=>{if(live&&currentWorkspace()){revoked.current=true;++sequence.current;setPage(null);setError(message);}};
  const stopGrants=listen<{pluginId:string;revoked?:boolean}>('plugin-host-grants-changed',event=>{if(event.payload.revoked!==false&&(event.payload.pluginId===resource.ownerPluginId||event.payload.pluginId==='*'))revoke();});
  const cleared=(pluginId?:string)=>{if(!pluginId||pluginId===resource.ownerPluginId)revoke('插件保存的内容已清理，请重新打开面板');};
  const localClear=(event:Event)=>cleared((event as CustomEvent<{pluginId?:string}>).detail?.pluginId);
  window.addEventListener('poem-plugin-contributions-cleared',localClear);
  const stopClear=listen<{pluginId:string}>('plugin-contributions-cleared',event=>cleared(event.payload.pluginId));
  const stopPages=listen<{pluginId:string;workspace:string;pageId:string}>('plugin-pages-changed',event=>{if(resource.pluginPageId&&event.payload.pluginId===resource.ownerPluginId&&event.payload.pageId===resource.pluginPageId&&sameWorkspace(event.payload.workspace,workspace)){setPage(null);refresh();}});
  const stopSource=listen('plugin-source-policy-changed',()=>{if(live&&currentWorkspace()){++sequence.current;setPage(null);refresh();}});
  return()=>{live=false;++sequence.current;window.removeEventListener('poem-plugin-catalog-changed',refresh);window.removeEventListener('poem-plugin-host-grants-changed',refresh);window.removeEventListener('poem-plugin-contributions-cleared',localClear);void stop.then(fn=>fn()).catch(()=>{});void stopGrants.then(fn=>fn()).catch(()=>{});void stopClear.then(fn=>fn()).catch(()=>{});void stopPages.then(fn=>fn()).catch(()=>{});void stopSource.then(fn=>fn()).catch(()=>{});};
 },[resource.ownerPluginId,resource.pluginPanelId,resource.pluginPageId,resource.sessionId,resource.revision,resource.pluginOpenToken,workspace,version,refresh]);
 if(error)return <div role="alert" className="p-4 text-sm"><p>{error}</p><button className="mt-3 rounded border px-3 py-2" onClick={()=>void retry()}>重新加载</button></div>;
 if(!page)return <p role="status" className="p-4 text-sm">正在加载插件面板…</p>;
 return <div className="flex min-h-0 flex-1 flex-col"><div className="border-b border-[var(--color-border)] px-3 py-2 text-xs opacity-60">{resource.ownerPluginId} · {page.title}</div><PluginFrame pluginId={resource.ownerPluginId!} sourceHtml={page.html} expectedRevision={resource.revision} sessionId={resource.sessionId} placement="sidebar" onChat={noop}/></div>;
}
