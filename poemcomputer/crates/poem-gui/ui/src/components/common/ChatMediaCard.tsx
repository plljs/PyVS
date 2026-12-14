import { formatInvokeError } from '../../utils/errors';
import { translateCurrent, useI18n as useLocaleRefresh } from "../../i18n";
import { useEffect, useState } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { ChevronRight, Image as ImageIcon, RotateCcw } from 'lucide-react';
import { ResourceLink } from './ResourceLink';
import { usePanelStore } from '../../stores/usePanelStore';
import { useSessionStore } from '../../stores/useSessionStore';
import { type ChatMedia, mediaSource } from '../../utils/chatMedia';
export function ChatMediaCard({media,sessionId}:{media:ChatMedia;sessionId?:string}) {
  useLocaleRefresh();
  const [expanded,setExpanded]=useState(false);const [loaded,setLoaded]=useState('');const [error,setError]=useState('');const [retry,setRetry]=useState(0);
  const panelOwner=usePanelStore(state=>state.panels.find(p=>p.id===state.activePanelId)?.sessionId);
  const currentOwner=useSessionStore(state=>state.currentSession?.id);
  const owner=sessionId||panelOwner||currentOwner;
  useEffect(()=>{let disposed=false;setLoaded('');setError('');if(!expanded)return;
    if(!mediaSource(media.src)){setError(translateCurrent("ui.text.bd8c4fd30f10"));return;}
    if(/^(https?:\/\/|data:)/i.test(media.src)){setLoaded(media.src);return;}
    if(!owner){setError(translateCurrent("ui.text.0e761f565b82"));return;}
    invoke<{kind:string;content:string}>('read_workspace_file',{path:media.src,sessionId:owner}).then(file=>{if(disposed)return;if(file.kind!=='image')throw new Error(translateCurrent("ui.text.7fc0ef2fbdf7"));setLoaded(file.content);}).catch(reason=>{if(!disposed)setError(formatInvokeError(reason));});
    return()=>{disposed=true;};
  },[expanded,media.src,owner,retry]);
  return <span className="my-2 block overflow-hidden rounded-lg border text-xs" style={{borderColor:'var(--color-border)',background:'var(--color-bg-secondary)'}}>
    <button type="button" aria-expanded={expanded} onClick={()=>setExpanded(v=>!v)} className="flex w-full items-center gap-2 px-3 py-2 text-left"><ChevronRight className={`h-4 w-4 shrink-0 transition-transform ${expanded?'rotate-90':''}`}/><ImageIcon className="h-4 w-4 shrink-0"/><span className="min-w-0 flex-1 truncate" title={media.title}>{media.title}</span><span className="shrink-0 opacity-60">{expanded?translateCurrent("ui.text.afd4b783536b"):translateCurrent("ui.text.9e27662a1d73")}</span></button>
    {expanded&&<span className="block border-t p-3" style={{borderColor:'var(--color-border)'}}>
      {error?<span role="alert" className="block break-words">{translateCurrent("ui.text.9852e72c975a")}{error}<button type="button" onClick={()=>{setError('');setRetry(v=>v+1);}} className="ml-2 inline-flex items-center gap-1"><RotateCcw className="h-3 w-3"/>{translateCurrent("ui.text.b8784c8dd563")}</button></span>:!loaded?<span role="status">{translateCurrent("ui.text.21bd738e0d71")}</span>:media.kind==='audio'?<audio controls preload="metadata" src={loaded}/>:<img src={loaded} alt={media.title} referrerPolicy="no-referrer" loading="lazy" className="max-h-[480px] max-w-full rounded object-contain" onError={()=>setError(translateCurrent("ui.text.cd9cc62100fe"))}/>}
      {!media.src.startsWith('data:')&&<span className="mt-2 block"><ResourceLink href={media.src} sessionId={owner}>{translateCurrent("ui.text.82b3a18f036e")}</ResourceLink></span>}
    </span>}
  </span>;
}
export function ChatMediaGallery({items,sessionId}:{items:ChatMedia[];sessionId?:string}) {
  useLocaleRefresh();return <div className="space-y-2">{items.map((media,index)=><ChatMediaCard key={`${index}:${media.src.slice(0,200)}:${media.src.length}`} media={media} sessionId={sessionId}/>)}</div>;}
