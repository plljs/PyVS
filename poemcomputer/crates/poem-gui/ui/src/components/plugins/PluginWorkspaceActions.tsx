import {useSessionStore} from '../../stores/useSessionStore';
import {useEffect,useRef,useState} from 'react';
import {FileText,Link,MessageSquare,Plug,Wrench,X,Loader2,Settings} from 'lucide-react';
import {usePluginWorkspaceStore,sameWorkspace,type WorkspaceAction} from '../../stores/usePluginWorkspaceStore';
import {useConfigStore} from '../../stores/useConfigStore';
import {useUIStore} from '../../stores/useUIStore';
import {executeWorkspaceAction,restorePluginWorkspaceActions} from '../../utils/pluginWorkspace';
import {pluginHost} from '../../utils/pluginHost';
import {loadPluginCatalog} from '../../utils/pluginCatalog';
import {formatInvokeError} from '../../utils/errors';
import {useI18n} from '../../i18n';
import {listenForPluginActionChanges} from '../../utils/pluginActionEvents';
export function PluginWorkspaceActions(){
 const {t}=useI18n();
 const actions=usePluginWorkspaceStore(s=>s.actions);
 const workspace=useConfigStore(s=>s.config?.working_directory||'');
 const sessionId=useSessionStore(s=>s.currentSession?.id);
 const [restoreFailureState,setRestoreFailureState]=useState<{workspace:string;plugins:string[]}|null>(null);
 const [restoreNoticeDismissed,setRestoreNoticeDismissed]=useState(false);
 const restoreFailures=restoreFailureState&&sameWorkspace(restoreFailureState.workspace,workspace)?restoreFailureState.plugins:[];
 const [busy,setBusy]=useState(''),[result,setResult]=useState<{workspace:string;sessionId:string;text:string}|null>(null);const running=useRef<object|null>(null);
 const identity=useRef({workspace,active:true});if(identity.current.workspace!==workspace)identity.current={workspace,active:true};
 useEffect(()=>{const owner=identity.current;owner.active=true;running.current=null;setBusy('');setRestoreFailureState(null);setRestoreNoticeDismissed(false);return()=>{owner.active=false;};},[workspace]);
 const run=async(action:WorkspaceAction,remove=false)=>{
  const owner=identity.current;
  const current=()=>identity.current===owner&&owner.active&&sameWorkspace(workspace,useConfigStore.getState().config?.working_directory||'');
  if(running.current||!current()||!sameWorkspace(action.workspace,workspace)||!usePluginWorkspaceStore.getState().actions.includes(action))return;
  const operation={};running.current=operation;setBusy(action.pluginId+':'+action.id);setResult(null);
  const checkpoint=()=>{if(!current()||running.current!==operation)throw new Error('Workspace action is no longer active');};
  try{
   if(remove){await pluginHost(action.pluginId,action.revision).request('workspace.actions.remove',{id:action.id});usePluginWorkspaceStore.getState().removeSnapshots([action]);}
   else{await executeWorkspaceAction(action,checkpoint,(value,resultSessionId)=>{checkpoint();setResult({workspace:action.workspace,sessionId:resultSessionId,text:(JSON.stringify(value,null,2)||'null').slice(0,128000)});});checkpoint();}
  }catch(error){if(current()&&running.current===operation)useUIStore.getState().addToast({type:'error',message:formatInvokeError(error)});}
  finally{if(running.current===operation){running.current=null;if(current())setBusy('');}}
 };
 const resultText=result&&sameWorkspace(result.workspace,workspace)&&result.sessionId===sessionId?result.text:'';
 const visible=actions.filter(a=>sameWorkspace(a.workspace,workspace));
 useEffect(()=>{
  let active=true;let sequence=0;
  const refresh=async()=>{
   const token=++sequence;
   const current=()=>active&&token===sequence&&sameWorkspace(workspace,useConfigStore.getState().config?.working_directory||'');

   try{
    const restored=await restorePluginWorkspaceActions(()=>{if(!current())throw new Error('Workspace action refresh is no longer active');},plugins=>{if(current())setRestoreFailureState({workspace,plugins});});
    if(!restored)return;
    if(!current())return;
    const registered=usePluginWorkspaceStore.getState().actions;
    const catalog=await loadPluginCatalog();
    for(const id of new Set(registered.filter(a=>sameWorkspace(a.workspace,workspace)).map(a=>a.pluginId))){
     const owner=catalog.items.find(item=>item.kind==='plugin'&&item.id===id&&item.enabled);
     if(!current())return;
     if(!owner){usePluginWorkspaceStore.getState().removeSnapshots(registered.filter(a=>a.pluginId===id&&sameWorkspace(a.workspace,workspace)));continue;}
     const description=await pluginHost(id).describe();
     if(current())usePluginWorkspaceStore.getState().removeSnapshots(registered.filter(a=>a.pluginId===id&&sameWorkspace(a.workspace,workspace)&&a.revision!==description.revision));
    }
  }catch(error){
   if(current())setRestoreFailureState({workspace,plugins:[`插件入口恢复失败：接口 load_plugin_workspace_actions，${formatInvokeError(error)}`]});
   console.warn('[plugin-workspace]',error);
  }
  };
  void refresh();const changed=()=>void refresh();window.addEventListener('poem-plugin-catalog-changed',changed);window.addEventListener('poem-plugin-host-grants-changed',changed);window.addEventListener('poem-plugin-contributions-cleared',changed);
  const stopNative=listenForPluginActionChanges(workspace,changed);
  return()=>{active=false;++sequence;stopNative();window.removeEventListener('poem-plugin-catalog-changed',changed);window.removeEventListener('poem-plugin-host-grants-changed',changed);window.removeEventListener('poem-plugin-contributions-cleared',changed);};
 },[workspace,actions.length]);
 useEffect(()=>{setResult(null);},[workspace,sessionId]);
 if((!visible.length&&!restoreFailures.length)||(restoreFailures.length>0&&restoreNoticeDismissed))return null;
 const icons={pdf:FileText,file:FileText,url:Link,chat:MessageSquare,tool:Wrench,settings:Settings,plugin:Plug};
 return <section aria-label={t('plugins.workspace.actions')} className="shrink-0 border-b border-[var(--color-border)] px-4 py-2" style={{background:'var(--color-bg-primary)'}}>
  {restoreFailures.length>0&&!restoreNoticeDismissed&&<div role="status" className="mb-1 flex items-start gap-2 text-xs text-amber-500">
   <div className="min-w-0 flex-1"><p>{t('plugins.workspace.restoreUnavailable')}</p><ul className="mt-1 list-disc pl-4">{(restoreFailures.filter(Boolean).length?restoreFailures.filter(Boolean):['未能读取插件入口；请在插件设置中查看插件状态和诊断']).map((failure,index)=><li key={`${failure}-${index}`} className="break-all">{failure}</li>)}</ul></div>
   <button type="button" aria-label="关闭插件入口错误提示" title="关闭提示" className="shrink-0 rounded p-1 opacity-70 hover:opacity-100" onClick={()=>setRestoreNoticeDismissed(true)}><X size={14}/></button>
  </div>}
  <div className="flex items-center gap-2"><span className="shrink-0 text-xs opacity-60"><Plug size={14} className="mr-1 inline"/>{t('plugins.workspace.actions')}</span><div className="flex min-w-0 flex-1 gap-2 overflow-x-auto">
   {visible.map(action=>{const key=action.pluginId+':'+action.id;const Icon=icons[action.target.type];return <div key={key} className="flex shrink-0 items-center rounded-lg border border-[var(--color-border)] text-xs">
    <button disabled={!!busy} title={`${action.pluginId} · ${action.description||action.title}`} className="flex items-center gap-2 px-3 py-2 hover:opacity-75 disabled:opacity-50" onClick={()=>void run(action)}>{busy===key?<Loader2 size={14} className="animate-spin"/>:<Icon size={14}/>}<span>{action.title}</span></button>
    <button aria-label={t('plugins.workspace.remove',{title:action.title})} disabled={!!busy} className="mr-1 rounded p-1 opacity-50 hover:opacity-100" onClick={()=>void run(action,true)}><X size={12}/></button>
   </div>;})}
  </div></div>
  {resultText&&<details open className="mt-2 rounded-lg border border-[var(--color-border)] p-3"><summary className="text-xs">{t('plugins.workspace.result')}</summary><pre className="mt-2 max-h-48 overflow-auto whitespace-pre-wrap break-all text-xs">{resultText}</pre></details>}
 </section>;
}

