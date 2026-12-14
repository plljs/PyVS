import {invoke} from '@tauri-apps/api/core';
import {useSessionStore} from '../stores/useSessionStore';
import {usePanelStore} from '../stores/usePanelStore';
import {useMessageStore,type Message} from '../stores/useMessageStore';
/** Reconcile persisted history without overwriting newer streamed assistant content. */
export function mergePluginMessages(persisted:Message[],live:Message[]):Message[]{
 const current=new Map(live.map(message=>[message.id,message]));
 const known=new Set(persisted.map(message=>message.id));
 return [...persisted.map(message=>message.role==='assistant'&&['complete','error','cancelled'].includes(message.status)?message:current.get(message.id)||message),...live.filter(message=>!known.has(message.id))];
}
export async function syncPluginSession(sessionId:string){
 const persisted=await invoke<Message[]>('get_session_messages_by_id',{sessionId});
 const state=usePanelStore.getState();const panel=state.findPanelBySessionId(sessionId);if(!panel)return;
 const active=state.activePanelId===panel.id&&useSessionStore.getState().currentSession?.id===sessionId;
 const messages=mergePluginMessages(persisted,active?useMessageStore.getState().messages:panel.messages);
 state.setPanelMessages(panel.id,messages);
 if(active&&usePanelStore.getState().getActivePanel()?.sessionId===sessionId&&useSessionStore.getState().currentSession?.id===sessionId)useMessageStore.getState().replaceMessagesRaw(messages);
}
