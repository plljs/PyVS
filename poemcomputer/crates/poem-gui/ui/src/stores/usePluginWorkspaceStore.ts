import {create} from 'zustand';
import type {SettingsTab} from './useUIStore';
export type WorkspaceActionTarget =
 | {type:'pdf'|'file';path:string}
 | {type:'url';url:string;mode?:'workspace'|'external'}
 | {type:'chat';sessionId:string}
 | {type:'tool';name:string;input:Record<string,unknown>}
 | {type:'settings';tab:SettingsTab}
 | {type:'plugin'};
export interface WorkspaceAction {id:string;title:string;description:string;target:WorkspaceActionTarget;pluginId:string;revision:string;workspace:string}
export function sameWorkspace(a:string,b:string){const clean=(s:string)=>s.replace(/\\/g,'/').replace(/\/+$/,'');const x=clean(a),y=clean(b);return /^[a-z]:/i.test(x)?x.toLowerCase()===y.toLowerCase():x===y;}
export const usePluginWorkspaceStore=create<{actions:WorkspaceAction[];replaceWorkspace:(workspace:string,actions:WorkspaceAction[])=>void;register:(action:WorkspaceAction)=>void;remove:(pluginId:string,id:string,workspace?:string)=>void;removeSnapshots:(actions:WorkspaceAction[])=>void;clearPlugin:(pluginId:string)=>void}>((set)=>({
 actions:[],
 replaceWorkspace:(workspace,actions)=>set(state=>{
  const current=actions.filter(action=>sameWorkspace(action.workspace,workspace)).slice(0,128);
  const cached=state.actions.filter(action=>!sameWorkspace(action.workspace,workspace)).slice(0,128-current.length);
  return {actions:[...current,...cached]};
 }),
 register:action=>set(state=>{
  const entries=state.actions.filter(a=>!(a.pluginId===action.pluginId&&a.id===action.id&&sameWorkspace(a.workspace,action.workspace)));
  const current=entries.filter(a=>sameWorkspace(a.workspace,action.workspace));
  if(current.filter(a=>a.pluginId===action.pluginId).length>=32||current.length>=128)throw new Error('Workspace action limit reached');
  const cached=entries.filter(a=>!sameWorkspace(a.workspace,action.workspace)).slice(0,127-current.length);
  return {actions:[...current,...cached,action]};
 }),
 remove:(pluginId,id,workspace)=>set(state=>({actions:state.actions.filter(a=>a.pluginId!==pluginId||a.id!==id||(workspace!==undefined&&!sameWorkspace(a.workspace,workspace)))})),
 removeSnapshots:actions=>set(state=>({actions:state.actions.filter(action=>!actions.includes(action))})),
 clearPlugin:pluginId=>set(state=>({actions:state.actions.filter(a=>a.pluginId!==pluginId)})),
}));
