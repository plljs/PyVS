import {invoke} from '@tauri-apps/api/core';
import {sameWorkspace} from '../stores/usePluginWorkspaceStore';
export interface ChatContributionEntry {id:string;title:string;html?:string|null;body?:string;panelId?:string|null}
export interface ChatContributions {pluginId:string;workspace:string;sessionId:string;revision:string;panels:ChatContributionEntry[];cards:ChatContributionEntry[]}
export interface ChatContributionFailure {pluginId:string;method:string;code:string;message:string}
const MAX_CONCURRENT_LOADS=4;

/** Keep failures local and stop queued work after the caller loses ownership. */
export async function loadPluginChatContributions(pluginIds:string[],sessionId:string,workspace:string,current:()=>boolean,blocked:(id:string)=>boolean){
 const ids=[...new Set(pluginIds)];let next=0;
 const items:Array<ChatContributions|undefined>=[],unavailable:Array<ChatContributionFailure|undefined>=[];
 const worker=async()=>{
  while(current()&&next<ids.length){
   const index=next++,id=ids[index];if(blocked(id))continue;
   try{
    const value=await invoke<ChatContributions>('load_plugin_chat_workspace',{pluginId:id,sessionId});
    if(!current())return;if(blocked(id))continue;
    const entry=(value:ChatContributionEntry)=>value&&typeof value.id==='string'&&typeof value.title==='string'&&(value.html==null||typeof value.html==='string')&&(value.body===undefined||typeof value.body==='string')&&(value.panelId==null||typeof value.panelId==='string');
    // LSP-only plugins legitimately have no chat contribution. Older hosts
    // returned that empty envelope without a revision; accept it when there
    // is no panel/card data so a non-chat plugin cannot poison the whole chat
    // contribution load.
    const emptyResult=Array.isArray(value.panels)&&Array.isArray(value.cards)&&value.panels.length===0&&value.cards.length===0;
    // An empty result carries no plugin-owned data. Treat it as a valid
    // no-contribution response even when an older host omitted or normalized
    // its ownership envelope differently; there is nothing to render or act
    // on, so rejecting it only creates a false unavailable-plugin warning.
    if(emptyResult){items[index]={pluginId:id,sessionId,workspace,revision:typeof value.revision==='string'?value.revision:'',panels:[],cards:[]};continue;}
    if(value.pluginId!==id||value.sessionId!==sessionId||typeof value.revision!=='string'||typeof value.workspace!=='string'||!sameWorkspace(value.workspace,workspace)||!value.panels.every(entry)||!value.cards.every(entry))throw new Error('Invalid contribution owner or result');
    items[index]={...value,revision:typeof value.revision==='string'?value.revision:''};
   }catch(error){
    if(current()&&!blocked(id)){
     const message=error instanceof Error?error.message:String(error);
     const code=(error&&typeof error==='object'&&'code' in error&&typeof (error as {code?:unknown}).code==='string')?(error as {code:string}).code:
       message.includes('not found')?'plugin.not_installed':message.includes('disabled')?'plugin.disabled':message.includes('permission')?'plugin.permission_missing':message.includes('workspace')?'plugin.workspace_mismatch':message.includes('revision')?'plugin.revision_mismatch':'plugin.contribution_unavailable';
     unavailable[index]={pluginId:id,method:'load_plugin_chat_workspace',code,message};
    }
   }
  }
 };
 await Promise.all(Array.from({length:Math.min(MAX_CONCURRENT_LOADS,ids.length)},worker));
 return current()?{items:items.filter((item):item is ChatContributions=>!!item),unavailable:unavailable.filter((item):item is ChatContributionFailure=>!!item)}:{items:[],unavailable:[]};
}
