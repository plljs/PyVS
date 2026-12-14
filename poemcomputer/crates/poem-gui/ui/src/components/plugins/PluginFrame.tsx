import {publicPluginPageResult} from '../../utils/pluginPageResults';
import {usePluginWorkspaceStore,sameWorkspace} from '../../stores/usePluginWorkspaceStore';
import {loadPluginCatalog} from '../../utils/pluginCatalog';
import {applyPluginWorkspaceResult} from '../../utils/pluginWorkspace';
import {preparePluginPage,type PluginPageBundle} from '../../utils/pluginPageAssets';
import {syncPluginSession} from '../../utils/pluginSession';
import {useSessionStore,type Session} from '../../stores/useSessionStore';
import {useConfigStore} from '../../stores/useConfigStore';
import {translateCurrent} from '../../i18n';
import {invoke} from '@tauri-apps/api/core';
import {listen} from '@tauri-apps/api/event';
import {type ReactNode,useEffect,useMemo,useRef,useState} from 'react';
import {pluginFrameDocument,pluginHost,pluginLocale} from '../../utils/pluginHost';
import {toPluginHostError} from '../../utils/pluginHostErrors';
import {usePanelStore} from '../../stores/usePanelStore';
export type PluginPagesHandler=(method:string,params:Record<string,unknown>,validated:unknown,assertActive?:()=>void)=>unknown;
export function PluginFrame({pluginId,onChat,children,sourceHtml,onPages,sessionId,placement,expectedRevision}:{pluginId:string;onChat:()=>void;children?:ReactNode;sourceHtml?:string;onPages?:PluginPagesHandler;sessionId?:string;placement?:string;expectedRevision?:string}) {
 const [html,setHtml]=useState<string|null>(null),[error,setError]=useState(''),[runtimeError,setRuntimeError]=useState(''),[revision,setRevision]=useState(0);
 const [loadedChannel,setLoadedChannel]=useState<string|null>(null);
 const workspace=useConfigStore(s=>s.config?.working_directory||'');
 const ownerRevision=useRef<{pluginId:string;workspace:string;revision:string}|null>(null);
 const frame=useRef<HTMLIFrameElement>(null);
 const channel=useMemo(()=>crypto.randomUUID(),[pluginId,sourceHtml,revision,sessionId,placement,workspace,expectedRevision]);
 const liveChannel=useRef(channel);liveChannel.current=channel;
 // 应用语言变了：不重建页面（会丢失页面状态），只给已经打开的页面发一条 locale 事件，页面用 PoemHost.on 监听后自行切换。
 const language=useConfigStore(s=>s.config?.language);
 const sentLocale=useRef(pluginLocale(language));
 useEffect(()=>{
  const next=pluginLocale(language);
  if(sentLocale.current===next)return;
  sentLocale.current=next;
  frame.current?.contentWindow?.postMessage({channel:liveChannel.current,event:'locale',data:{locale:next}},'*');
 },[language]);
 const doc=useMemo(()=>html===null||loadedChannel!==channel?undefined:pluginFrameDocument(html,channel,{sessionId,placement,locale:pluginLocale(useConfigStore.getState().config?.language)}),[html,loadedChannel,channel,sessionId,placement]);
 useEffect(()=>{
  let active=true;setHtml(null);setError('');setRuntimeError('');
  const current=()=>active&&liveChannel.current===channel&&sameWorkspace(workspace,useConfigStore.getState().config?.working_directory||'');
  const load=async()=>{
   const catalog=await loadPluginCatalog();
   if(!catalog.items.some(item=>item.kind==='plugin'&&item.id===pluginId&&item.enabled))throw new Error('插件已禁用或卸载');
   const owner=await pluginHost(pluginId).describe();
   if(!current())return;
   if(expectedRevision&&owner.revision!==expectedRevision)throw new Error('插件贡献版本已过期，请从当前插件重新打开');
   if(ownerRevision.current?.pluginId===pluginId&&sameWorkspace(ownerRevision.current.workspace,workspace)&&ownerRevision.current.revision!==owner.revision)throw new Error('插件已更新，请关闭旧页面并重新打开');
   const value=sourceHtml!==undefined?sourceHtml:await invoke<PluginPageBundle|null>('load_plugin_page_bundle',{pluginId}).then(bundle=>bundle?preparePluginPage(bundle):null);
   const latest=await pluginHost(pluginId).describe();
   if(!current())return;
   if(latest.revision!==owner.revision||!sameWorkspace(latest.workspace,workspace))throw new Error('插件在加载期间已更新，请重新打开');
   ownerRevision.current={pluginId,workspace,revision:owner.revision};
   setHtml(value);setLoadedChannel(channel);
  };
  void load().catch(reason=>{if(current())setError(String(reason));});
  return()=>{active=false;};
 },[pluginId,sourceHtml,revision,workspace,expectedRevision,channel]);
 useEffect(()=>{
  let active=true,lastId=0;const inFlight=new Set<string>();const taskIds=new Map<string,string>();const cancelledRequests=new Set<string>();const stops:Array<()=>void>=[];const cancelTasks=()=>{for(const requestId of taskIds.values())void pluginHost(pluginId).request('tasks.cancel',{requestId}).catch(()=>{});};
  const assertCurrent=()=>{if(!active||liveChannel.current!==channel||!sameWorkspace(workspace,useConfigStore.getState().config?.working_directory||''))throw new Error('Plugin page was closed or its workspace changed');};
  const handle=async(event:MessageEvent)=>{
   if(!active||liveChannel.current!==channel||!sameWorkspace(workspace,useConfigStore.getState().config?.working_directory||''))return;
   const data=event.data;
   if(event.source!==frame.current?.contentWindow||data?.source!=='poem-plugin-sdk'||data.channel!==channel)return;
   if(data.event==='cancel-request'){if(typeof data.requestId==='string'&&Array.from(taskIds.values()).includes(data.requestId)){cancelledRequests.add(data.requestId);void pluginHost(pluginId).request('tasks.cancel',{requestId:data.requestId}).catch(()=>{});}return;}
   if(data.event==='page-error'){setRuntimeError(String(data.error||'Plugin page error').slice(0,2000));return;}
   if(typeof data.id!=='string'||typeof data.method!=='string'||data.method.length>80)return;
   const serial=Number(data.id);if(!Number.isSafeInteger(serial)||serial<=lastId)return;lastId=serial;
   const target=event.source as Window;
   const reply=(payload:unknown)=>{if(active&&liveChannel.current===channel&&sameWorkspace(workspace,useConfigStore.getState().config?.working_directory||'')&&target===frame.current?.contentWindow)target.postMessage({channel,id:data.id,...payload as object},'*');};
   if(inFlight.size>=16){reply({error:toPluginHostError({code:'plugin.limit_exceeded',message:'Too many concurrent plugin requests. Wait for pending requests to finish.',retryable:false,outcomeUnknown:false,requestId:null},data.params?._requestId)});return;}
   inFlight.add(data.id);let nativeStarted=false;
   try{
    const params=data.params??{};if(!params||typeof params!=='object'||Array.isArray(params))throw new Error('Plugin request params must be an object');
    if(JSON.stringify(params).length>(['storage.migrations.commit','tasks.status'].includes(data.method)?8:2)*1024*1024)throw new Error('Plugin request is too large');
    const owner=ownerRevision.current;if(!owner||owner.pluginId!==pluginId||!sameWorkspace(owner.workspace,workspace))throw new Error('Plugin page is not ready');const api=pluginHost(pluginId,owner.revision);const requestId=typeof params._requestId==='string'?params._requestId:Date.now()+':'+channel+':'+data.id;const assertRequestCurrent=()=>{assertCurrent();if(cancelledRequests.has(requestId))throw new Error('Plugin request cancelled before UI delivery');};const request=(method:string,params:Record<string,unknown>)=>{assertRequestCurrent();taskIds.set(data.id,requestId);nativeStarted=true;return api.request(method,{...params,_requestId:requestId});};let result:unknown;
    assertRequestCurrent();if(data.method==='host.describe')result=await api.describe();
    else if(data.method==='workspace.open'){await request('workspace.open',{sessionId:params.sessionId});assertRequestCurrent();await usePanelStore.getState().openSession(params.sessionId,assertRequestCurrent);assertRequestCurrent();await syncPluginSession(params.sessionId);assertRequestCurrent();onChat();result=null;}
    else {
     result=await request(data.method,params);assertRequestCurrent();
     if(data.method.startsWith('workspace.panels.')||data.method.startsWith('chat.cards.')||data.method==='documents.open'||(data.method==='navigation.open'||data.method==='navigation.external')||data.method.startsWith('workspace.actions.')){const opensChat=data.method==='workspace.panels.open'||data.method==='documents.open'||((data.method==='navigation.open'||data.method==='navigation.external')&&(result as {mode?:string})?.mode==='workspace');result=await applyPluginWorkspaceResult(pluginId,data.method,params,result,assertRequestCurrent);assertRequestCurrent();if(opensChat)onChat();}
     if(data.method.startsWith('pages.')){if(onPages)result=await onPages(data.method,params,result,assertRequestCurrent);else if(data.method==='pages.open')result=await applyPluginWorkspaceResult(pluginId,data.method,params,result,assertRequestCurrent);assertRequestCurrent();result=publicPluginPageResult(data.method,result);}
     if(data.method==='chat.create'&&result&&typeof result==='object'&&'id' in result){useSessionStore.getState().rememberSession(result as Session);await usePanelStore.getState().openSession(String(result.id),assertRequestCurrent);}
     if(data.method==='chat.send'&&params.sessionId)await syncPluginSession(params.sessionId);
     if(data.method==='chat.copy')await navigator.clipboard.writeText(String((result as {markdown:string}).markdown));
     if(data.method==='chat.rename'||data.method==='chat.delete')await useSessionStore.getState().refreshSessions();
     if(data.method==='settings.patch')await useConfigStore.getState().loadConfig();
    }
    assertRequestCurrent();reply({result});
   }catch(reason){reply({error:toPluginHostError(reason,taskIds.get(data.id)||data.params?._requestId,nativeStarted)});}
   finally{inFlight.delete(data.id);const completedRequestId=taskIds.get(data.id);if(completedRequestId)cancelledRequests.delete(completedRequestId);taskIds.delete(data.id);if(data.method.startsWith('extensions.')||data.method.startsWith('mcp.')||['skills.install','skills.remove','skills.enable'].includes(data.method)||data.method==='settings.patch')window.dispatchEvent(new Event('poem-plugin-catalog-changed'));}
  };
  // Native query events contain complete chat/tool payloads. They are not a
  // capability-bearing stream: sending a message or running a tool must never
  // subscribe this frame to later queries (or sibling frames of the plugin).
  // Use the authorized chat.send result and chat.messages snapshots instead.
  const subscribe=<T,>(name:string,callback:(payload:T)=>void)=>{void listen<T>(name,e=>{if(active)callback(e.payload);}).then(stop=>{if(active)stops.push(stop);else stop();}).catch(reason=>{if(active)setRuntimeError(String(reason));});};
  const disposeTransient=(reason:string)=>{if(!active||liveChannel.current!==channel)return;frame.current?.contentWindow?.postMessage({channel,event:'host-dispose'},'*');cancelTasks();usePluginWorkspaceStore.getState().clearPlugin(pluginId);active=false;setHtml(null);setError(reason);};
  const checkOwner=()=>{void Promise.all([loadPluginCatalog(),pluginHost(pluginId).describe()]).then(([catalog,owner])=>{if(!catalog.items.some(item=>item.kind==='plugin'&&item.id===pluginId&&item.enabled))throw new Error('Plugin disabled');if(active&&ownerRevision.current&&ownerRevision.current.revision!==owner.revision)disposeTransient('插件已更新，旧页面已释放，请重新打开');}).catch(()=>disposeTransient('插件已禁用或卸载，页面和在途任务已释放'));};
  const cleared=(event:Event)=>{const detail=(event as CustomEvent<{pluginId?:string}>).detail;if(!detail?.pluginId||detail.pluginId===pluginId)disposeTransient('插件保存的内容已清理，请重新打开');};
  window.addEventListener('poem-plugin-catalog-changed',checkOwner);window.addEventListener('poem-plugin-contributions-cleared',cleared);
  subscribe('plugin-source-policy-changed',checkOwner);
  window.addEventListener('message',handle);window.addEventListener('poem-plugin-host-grants-changed',cancelTasks);
  subscribe<{pluginId:string;revoked?:boolean}>('plugin-host-grants-changed',e=>{if(e.revoked!==false&&(e.pluginId===pluginId||e.pluginId==='*'))disposeTransient('插件权限已撤销，页面已释放');});
  subscribe<{pluginId:string}>('plugin-contributions-cleared',e=>{if(e.pluginId===pluginId)disposeTransient('插件保存的内容已清理，页面已释放');});
  return()=>{frame.current?.contentWindow?.postMessage({channel,event:'host-dispose'},'*');active=false;for(const requestId of taskIds.values())void pluginHost(pluginId).request('tasks.cancel',{requestId}).catch(()=>{});stops.forEach(stop=>stop());window.removeEventListener('poem-plugin-host-grants-changed',cancelTasks);window.removeEventListener('message',handle);window.removeEventListener('poem-plugin-catalog-changed',checkOwner);window.removeEventListener('poem-plugin-contributions-cleared',cleared);};
 },[pluginId,channel,onChat,onPages,workspace]);
 if(error)return <div role="alert" className="p-4 text-sm"><p>{error}</p><button className="mt-3 rounded border px-3 py-2" onClick={()=>{ownerRevision.current=null;setRevision(value=>value+1);}}>重新加载插件页面</button></div>;
 if(doc===undefined)return <>{children||<p role="status" className="p-4 text-sm">正在加载插件页面…</p>}</>;
 return <>{runtimeError&&<div role="alert" className="flex items-start gap-3 border-b p-3 text-xs text-red-500"><p className="mr-auto break-all">{runtimeError}</p><button onClick={()=>setRuntimeError('')}>关闭提示</button></div>}<iframe ref={frame} title={translateCurrent('ui.text.baa0d73a6bde')} sandbox="allow-scripts" srcDoc={doc} className="min-h-0 w-full flex-1 border-0" /></>;
}





