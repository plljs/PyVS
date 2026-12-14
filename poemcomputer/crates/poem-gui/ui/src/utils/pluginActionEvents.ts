import {listen} from '@tauri-apps/api/event';
import {sameWorkspace} from '../stores/usePluginWorkspaceStore';

/** Native commits refresh every mounted window in the affected workspace. */
export function listenForPluginActionChanges(workspace:string,refresh:()=>void):()=>void {
 let disposed=false;
 const stops=new Set<()=>void>();
 for(const name of ['plugin-workspace-actions-changed','plugin-contributions-cleared'])void listen<{workspace:string}>(name,event=>{
  if(!disposed&&typeof event.payload?.workspace==='string'&&sameWorkspace(workspace,event.payload.workspace))refresh();
 }).then(unlisten=>{
  if(disposed)unlisten();else stops.add(unlisten);
 }).catch(error=>console.warn('[plugin-action-events]',error));
 return()=>{disposed=true;for(const stop of stops)stop();stops.clear();};
}
