import {invoke} from '@tauri-apps/api/core';
import {loadPluginCatalog} from './pluginCatalog';
import {pluginHost} from './pluginHost';
import {usePluginWorkspaceStore,sameWorkspace,type WorkspaceAction} from '../stores/usePluginWorkspaceStore';
import {useConfigStore} from '../stores/useConfigStore';
import {usePanelStore} from '../stores/usePanelStore';
import {useSessionStore} from '../stores/useSessionStore';
import {useUIStore} from '../stores/useUIStore';
import type {ResourceSelection} from './resourceLinks';
export interface PluginDocumentPreview {path:string;kind:'pdf'|'image'|'markdown'|'html'|'code';content:string;revision:string}
let pendingResources:ResourceSelection[]=[];
let pluginOpenSequence=0;
export function takePluginResources(){const pending=pendingResources;pendingResources=[];return pending;}
function queueResource(resource:ResourceSelection){if(resource.kind==='plugin')resource={...resource,pluginOpenToken:++pluginOpenSequence};pendingResources=[...pendingResources.filter(r=>r.id!==resource.id),resource].slice(-16);window.dispatchEvent(new Event('poem-plugin-resource-ready'));}
export async function applyPluginWorkspaceResult(pluginId:string,method:string,params:Record<string,unknown>,result:unknown,assertActive?:()=>void){
 const workspace=useConfigStore.getState().config?.working_directory||'';
 const checkpoint=()=>{assertActive?.();if(!sameWorkspace(workspace,useConfigStore.getState().config?.working_directory||''))throw new Error('Workspace changed while applying plugin result');};
 checkpoint();
 const store=usePluginWorkspaceStore.getState();
 if(method.startsWith('workspace.panels.')||method.startsWith('chat.cards.')||method.startsWith('workspace.actions.')){
  const contribution=result as {revision?:string;workspace?:string};
  if(contribution?.revision){const catalog=await loadPluginCatalog();checkpoint();if(!catalog.items.some(item=>item.kind==='plugin'&&item.id===pluginId&&item.enabled))throw new Error('Plugin contribution owner is disabled or uninstalled');const current=await pluginHost(pluginId).describe();checkpoint();if(current.revision!==contribution.revision||!sameWorkspace(current.workspace,useConfigStore.getState().config?.working_directory||''))throw new Error('Plugin contribution belongs to an obsolete revision or workspace');}
 }
 if(method.startsWith('workspace.panels.')||method.startsWith('chat.cards.')||method==='documents.open'||method==='navigation.open'||method==='navigation.external'){
  const authorizedWorkspace=(result as {workspace?:string})?.workspace;
  if(authorizedWorkspace&&!sameWorkspace(authorizedWorkspace,useConfigStore.getState().config?.working_directory||''))throw new Error('Workspace changed while opening this resource');
 }
 if(method.startsWith('workspace.panels.')||method.startsWith('chat.cards.')){
  window.dispatchEvent(new CustomEvent('poem-plugin-chat-workspace-changed',{detail:{pluginId,sessionId:params.sessionId}}));
  if(method==='workspace.panels.open'){
   const panel=result as {id:string;title:string;sessionId:string;revision:string};
   await usePanelStore.getState().openSession(panel.sessionId,checkpoint);
   checkpoint();
   queueResource({id:`plugin-panel:${pluginId}:${panel.sessionId}:${panel.id}`,sessionId:panel.sessionId,kind:'plugin',target:panel.id,title:panel.title,ownerPluginId:pluginId,pluginPanelId:panel.id,revision:panel.revision});
   return {id:panel.id,title:panel.title,sessionId:panel.sessionId};
  }
  return result;
 }
 if(method==='pages.open'){
  const description=await pluginHost(pluginId).describe();
  checkpoint();
  if(!sameWorkspace(description.workspace,useConfigStore.getState().config?.working_directory||''))throw new Error('Workspace changed while opening plugin page');
  const sessionId=useSessionStore.getState().currentSession?.id;
  if(!sessionId)throw new Error('Open a chat session first');
  const page=result as {id:string;title:string};
  queueResource({id:`plugin-page:${pluginId}:${sessionId}:${page.id}`,sessionId,kind:'plugin',target:page.id,title:page.title,ownerPluginId:pluginId,pluginPageId:page.id,revision:description.revision});
  return {id:page.id,title:page.title};
 }
 if(method==='workspace.actions.register'){store.register(result as WorkspaceAction);return result;}
 if(method==='workspace.actions.list')return result;
 if(method==='workspace.actions.remove'){store.remove(pluginId,String(params.id),useConfigStore.getState().config?.working_directory||'');return null;}
 if(method==='documents.open'){
  const preview=result as PluginDocumentPreview;const sessionId=String((result as {sessionId?:string}).sessionId||params.sessionId||useSessionStore.getState().currentSession?.id||'');
  if(!sessionId)throw new Error('Open a chat session first');
  await usePanelStore.getState().openSession(sessionId,checkpoint);
  checkpoint();
  queueResource({id:`plugin:${pluginId}:${sessionId}:${preview.path}`,sessionId,kind:'file',target:preview.path,title:preview.path.split(/[\\/]/).pop()||preview.path,ownerPluginId:pluginId,preview});
  return {path:preview.path,kind:preview.kind,revision:preview.revision,sessionId};
 }
 if(method==='navigation.open'||method==='navigation.external'){
  const target=result as {url:string;mode:string};
  if(target.mode==='workspace'){
   const sessionId=useSessionStore.getState().currentSession?.id;
   if(!sessionId)throw new Error('Open a chat session before opening a workspace link');
   queueResource({id:`plugin:${pluginId}:url:${target.url}`,sessionId,kind:'web',target:target.url,title:new URL(target.url).hostname,ownerPluginId:pluginId});
  }
 }
 return result;
}
export async function executeWorkspaceAction(action:WorkspaceAction,assertActive?:()=>void,onToolResult?:(result:unknown,sessionId:string)=>void){
 const api=pluginHost(action.pluginId,action.revision);
 const sessionId=useSessionStore.getState().currentSession?.id;
 let sessionChanged=false,sessionBound=false;
 const unsubscribe=useSessionStore.subscribe((state,previous)=>{if(state.currentSession?.id!==previous.currentSession?.id)sessionChanged=true;});
 const checkpoint=()=>{assertActive?.();if(!sameWorkspace(action.workspace,useConfigStore.getState().config?.working_directory||''))throw new Error('Workspace changed; open this action in its registered workspace');if(sessionBound&&(sessionChanged||useSessionStore.getState().currentSession?.id!==sessionId))throw new Error('Chat session changed during this action. Inspect its task and affected state before retrying.');};
 try {
 checkpoint();
 const registered=await api.request<WorkspaceAction>('workspace.actions.resolve',{id:action.id,revision:action.revision});
 checkpoint();
 if(!registered||registered.id!==action.id||registered.pluginId!==action.pluginId||registered.revision!==action.revision||!sameWorkspace(registered.workspace,action.workspace))throw new Error('Workspace action identity changed; reload its current state');
 const target=registered.target;
 sessionBound=target.type==='pdf'||target.type==='file'||target.type==='tool'||target.type==='url'&&target.mode!=='external';
 checkpoint();
 if(target.type==='pdf'||target.type==='file'){
  if(!sessionId)throw new Error('Open a chat session first');
  const params={path:target.path,sessionId,kind:target.type};
  return await applyPluginWorkspaceResult(action.pluginId,'documents.open',params,await api.request('documents.open',params),checkpoint);
 }
 if(target.type==='url'){const params={url:target.url,...(target.mode?{mode:target.mode}:{})};return await applyPluginWorkspaceResult(action.pluginId,'navigation.open',params,await api.request('navigation.open',params),checkpoint);}
 if(target.type==='chat'){await api.request('workspace.open',{sessionId:target.sessionId});checkpoint();await usePanelStore.getState().openSession(target.sessionId,checkpoint);return;}
 if(target.type==='tool'){if(!sessionId)throw new Error('Open a chat session first');const result=await api.request('tools.call',{sessionId,name:target.name,input:target.input});checkpoint();onToolResult?.(result,sessionId);return result;}
 if(target.type==='settings'){await api.request('ui.settings',{tab:target.tab});checkpoint();useUIStore.getState().openSettings(target.tab);return;}
 if(target.type==='plugin'){const catalog=await loadPluginCatalog();checkpoint();const owner=catalog.items.find(item=>item.id===action.pluginId&&item.enabled);if(!owner?.ui?.route)throw new Error('Plugin page is unavailable');window.dispatchEvent(new CustomEvent('poem-plugin-navigate',{detail:{pluginId:action.pluginId,route:owner.ui.route}}));}
 } finally {unsubscribe();}
}

let actionRestoreSequence=0;
export async function restorePluginWorkspaceActions(assertActive?:()=>void,onDiagnostics?:(plugins:string[])=>void){
 const sequence=++actionRestoreSequence;
 const workspace=useConfigStore.getState().config?.working_directory||'';
 const snapshot=usePluginWorkspaceStore.getState().actions;
 let workspaceChanged=false;
 const unsubscribe=useConfigStore.subscribe((state,previous)=>{if(!sameWorkspace(state.config?.working_directory||'',previous.config?.working_directory||''))workspaceChanged=true;});
 try {
  const result=await invoke<{workspace:string;actions:WorkspaceAction[];diagnostics?:Array<{pluginId:string;method?:string;code:string}>}>('load_plugin_workspace_actions');
  if(sequence!==actionRestoreSequence||workspaceChanged||snapshot!==usePluginWorkspaceStore.getState().actions||!sameWorkspace(workspace,useConfigStore.getState().config?.working_directory||'')||!sameWorkspace(workspace,result.workspace))return false;
  assertActive?.();
  onDiagnostics?.((Array.isArray(result.diagnostics)?result.diagnostics:[]).slice(0,128).filter(item=>typeof item?.pluginId==='string').map(item=>`${item.pluginId} · 接口 ${item.method||'unknown interface'} · 错误码 ${item.code||'plugin.contribution_unavailable'}`));
  usePluginWorkspaceStore.getState().replaceWorkspace(workspace,result.actions);
  return true;
 } finally {unsubscribe();}
}
