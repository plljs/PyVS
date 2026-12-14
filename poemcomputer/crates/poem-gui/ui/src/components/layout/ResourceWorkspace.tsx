import {lazy,Suspense} from 'react';
import {pluginHost} from '../../utils/pluginHost';
const PdfPreview=lazy(()=>import('../common/PdfPreview').then(module=>({default:module.PdfPreview})));
import { formatInvokeError } from '../../utils/errors';
import { translateCurrent, useI18n as useLocaleRefresh } from "../../i18n";
import { useEffect, useRef, useState, useId } from 'react';
import { Code2, FolderOpen, Copy, RefreshCw, Eye, FileCode2, Pencil, Save, ExternalLink, type LucideIcon } from 'lucide-react';
import { normalizeDisplayPath } from '../../utils/pathDisplay';
import { invoke } from '@tauri-apps/api/core';
import ReactMarkdown from 'react-markdown';
import remarkGfm from 'remark-gfm';
import { CodeBlock } from '../common/CodeBlock';
import { ResourceLink } from '../common/ResourceLink';
import { changedFileAction } from '../../services/fileActions';
import { resourceUrlTransform, type ResourceSelection } from '../../utils/resourceLinks';
const retainedDrafts=new Map<string,{file:FilePreview;draft:string}>();
export function discardResourceDraft(id:string){retainedDrafts.delete(id);}
interface FilePreview {path:string;kind:'pdf'|'image'|'markdown'|'html'|'code';content:string;revision:string}
export function ResourceWorkspace({resource,onDirtyChange}:{resource:ResourceSelection;onDirtyChange:(id:string,dirty:boolean)=>void}) {
  useLocaleRefresh();
  const [file,setFile]=useState<FilePreview|null>(()=>retainedDrafts.get(resource.id)?.file||null);
  const [draft,setDraft]=useState(()=>retainedDrafts.get(resource.id)?.draft||'');const [error,setError]=useState('');const [busy,setBusy]=useState(false);
  const [mode,setMode]=useState<'preview'|'edit'|'source'>('preview');const [reload,setReload]=useState(0);
  const generation=useRef(0);
  const dirty=!!file && file.kind!=='image'&&file.kind!=='pdf' && draft!==file.content;
  useEffect(()=>{onDirtyChange(resource.id,dirty);if(file){if(dirty)retainedDrafts.set(resource.id,{file,draft});else retainedDrafts.delete(resource.id);}},[dirty,draft,file,resource.id,onDirtyChange]);
  useEffect(()=>{
    const token=++generation.current;
    if(resource.kind==='web') return;
    setBusy(true);setError('');
    (resource.preview&&reload===0?Promise.resolve(resource.preview):resource.ownerPluginId?pluginHost(resource.ownerPluginId).request<FilePreview>('documents.open',{path:resource.target,sessionId:resource.sessionId}):invoke<FilePreview>('read_workspace_file',{path:resource.target,sessionId:resource.sessionId})).then(result=>{
      if(token!==generation.current)return;
      const retained=retainedDrafts.get(resource.id);
      if(retained){setFile(retained.file);setDraft(retained.draft);if(retained.file.revision!==result.revision)setError(translateCurrent("ui.text.e5c30f8fa243"));}
      else{setFile(result);setDraft(result.content);}
    }).catch(reason=>{if(token===generation.current)setError(formatInvokeError(reason));}).finally(()=>{if(token===generation.current)setBusy(false);});
    return ()=>{generation.current++;};
  },[resource.target,resource.sessionId,resource.kind,reload]);
  const save=async()=>{
    if(!file||busy||!dirty)return;setBusy(true);setError('');
    try {const result=await invoke<FilePreview>('save_workspace_file',{path:file.path,sessionId:resource.sessionId,content:draft,revision:file.revision});setFile(result);}
    catch(reason){setError(formatInvokeError(reason));}finally{setBusy(false);}
  };
  const refresh=()=>{if(!dirty||window.confirm(translateCurrent("ui.text.cbf5e4e45114"))){retainedDrafts.delete(resource.id);setReload(value=>value+1);}};
  const path=file?.path||resource.target;
  const displayPath=resource.kind==='file'?normalizeDisplayPath(path):path;
  return <aside className="resource-workspace flex min-h-0 min-w-0 flex-1 flex-col" aria-label={resource.kind==='web'?translateCurrent("ui.text.8ddd43005d2a"):translateCurrent("ui.text.d30d65f78c5c")} data-file-path={resource.kind==='file'?path:undefined}>
    <header className="resource-toolbar flex shrink-0 items-center gap-1 border-b border-[var(--color-border)] p-2 text-xs">
      <span className="min-w-0 flex-1 truncate" title={displayPath}>{displayPath}{dirty?translateCurrent("ui.text.b9c47d16cedf"):''}</span>
      <div className="flex shrink-0 items-center gap-1">
      {resource.kind==='web'?<>
        <ResourceIconButton icon={RefreshCw} label={translateCurrent("ui.text.2b6041aa488c")} onClick={()=>{setError('');setReload(value=>value+1);}}/>
        <ResourceIconButton icon={ExternalLink} label={translateCurrent("ui.text.93372ebf2b3c")} onClick={()=>void invoke('open_web_link',{url:resource.target}).catch(reason=>setError(formatInvokeError(reason)))}/>
      </>:<>
        <ResourceIconButton icon={Code2} label={translateCurrent("ui.text.c3ca5407e6ef")} onClick={()=>void changedFileAction(path,'vscode')}/>
        <ResourceIconButton icon={FolderOpen} label={translateCurrent("ui.text.67546ffde1e4")} onClick={()=>void changedFileAction(path,'reveal')}/>
        <ResourceIconButton icon={Copy} label={translateCurrent("ui.text.3513e5476f90")} onClick={()=>void changedFileAction(displayPath,'copy')}/>
        <ResourceIconButton icon={RefreshCw} label={translateCurrent("ui.text.2b6041aa488c")} disabled={busy} onClick={refresh}/>
        {file&&file.kind!=='image'&&file.kind!=='pdf'&&<><span className="resource-toolbar-separator" aria-hidden="true"/>
          <ResourceIconButton icon={Eye} label={translateCurrent("ui.text.766d8bcd9d47")} pressed={mode==='preview'} onClick={()=>setMode('preview')}/>
          <ResourceIconButton icon={FileCode2} label={translateCurrent("ui.text.d5f6b9ee4847")} pressed={mode==='source'} onClick={()=>setMode('source')}/>
          <ResourceIconButton icon={Pencil} label={translateCurrent("ui.text.11ba0ef5d535")} pressed={mode==='edit'} onClick={()=>setMode('edit')}/>
          <ResourceIconButton icon={Save} label={translateCurrent("ui.text.e88e948d8c8e")} disabled={busy||!dirty} onClick={()=>void save()}/>
        </>}
      </>}
      </div>
    </header>
    {error&&<div role="alert" className="p-3 text-sm text-[var(--color-danger)]">{error}</div>}
    {resource.kind==='web'?<WebResourcePreview key={`${resource.target}:${reload}`} resource={resource}/>:
      busy&&!file?<p className="p-4">{translateCurrent("ui.text.b75809afbe0c")}</p>:file&&<div className="min-h-0 flex-1 overflow-auto p-3">
        {file.kind==='pdf'?<Suspense fallback={<p role="status">PDF…</p>}><PdfPreview content={file.content} title={resource.title}/></Suspense>:file.kind==='image'?<img alt={resource.title} src={file.content} className="mx-auto max-w-full object-contain" />:
        mode==='edit'?<textarea aria-label={translateCurrent("ui.text.8f1b1bc37c91", { p0: resource.title })} spellCheck={false} value={draft} onChange={event=>setDraft(event.target.value)} onKeyDown={event=>{
          if((event.ctrlKey||event.metaKey)&&event.key.toLowerCase()==='s'){event.preventDefault();void save();}
          if(event.key==='Tab'){event.preventDefault();const target=event.currentTarget;const start=target.selectionStart;const end=target.selectionEnd;setDraft(draft.slice(0,start)+'  '+draft.slice(end));requestAnimationFrame(()=>{target.selectionStart=target.selectionEnd=start+2;});}
        }} className="h-full min-h-[300px] w-full resize-none whitespace-pre bg-transparent outline-none" style={{fontFamily:'var(--font-mono)',fontSize:'var(--appearance-codeSize)',lineHeight:'var(--appearance-lineHeight)'}} />:
        mode==='preview'&&file.kind==='markdown'&&draft.length<200000?<div className="codex-markdown"><ReactMarkdown remarkPlugins={[remarkGfm]} urlTransform={resourceUrlTransform} components={{img:({src,alt})=><MarkdownImage src={src} alt={alt} basePath={path} sessionId={resource.sessionId}/>,a:({href,children})=><ResourceLink sessionId={resource.sessionId} basePath={path} href={href}>{children}</ResourceLink>}}>{draft}</ReactMarkdown></div>:
        mode==='preview'&&file.kind==='html'?<iframe title={resource.title} srcDoc={draft} sandbox="" className="h-full min-h-[500px] w-full border-0 bg-white" />:
        draft.length>200000?<pre className="whitespace-pre" style={{fontFamily:'var(--font-mono)',fontSize:'var(--appearance-codeSize)'}}>{draft}</pre>:<CodeBlock code={draft} language={resource.title.split('.').pop()} maxHeight="none" />}
      </div>}
  </aside>;
}

function WebResourcePreview({resource}:{resource:ResourceSelection}) {
  useLocaleRefresh();
  const [state,setState]=useState<'loading'|'requested'|'waiting'|'failed'>('loading');
  const [error,setError]=useState('');
  const [openingBrowser,setOpeningBrowser]=useState(false);
  const [externalOpened,setExternalOpened]=useState(false);
  const loadTimer=useRef<number|undefined>(undefined);
  const frame=useRef<HTMLIFrameElement>(null);
  useEffect(()=>{
    const target=frame.current;
    const onError=()=>complete('failed');
    target?.addEventListener('error',onError);
    loadTimer.current=window.setTimeout(()=>setState(current=>current==='loading'?'waiting':current),15000);
    return()=>{window.clearTimeout(loadTimer.current);target?.removeEventListener('error',onError);};
  },[]);
  const complete=(next:'requested'|'failed')=>{
    window.clearTimeout(loadTimer.current);
    setState(current=>current==='failed'?'failed':next);
  };
  const openBrowser=async()=>{
    setOpeningBrowser(true);setExternalOpened(false);setError('');
    try{await invoke('open_web_link',{url:resource.target});setExternalOpened(true);}
    catch(reason){setError(formatInvokeError(reason));}
    finally{setOpeningBrowser(false);}
  };
  return <>
    <div className="flex shrink-0 flex-wrap items-center gap-2 border-b border-[var(--color-border)] p-2 text-xs text-[var(--color-text-secondary)]">
      <p className="min-w-0 flex-1">{translateCurrent('resource.webEmbedHelp')}</p>
      <button type="button" disabled={openingBrowser} className="shrink-0 rounded px-2 py-1 text-[var(--color-accent)] disabled:opacity-50" onClick={()=>void openBrowser()}>{translateCurrent('ui.text.93372ebf2b3c')}</button>
    </div>
    <p role="status" className="px-3 py-2 text-xs text-[var(--color-text-secondary)]">{translateCurrent(state==='loading'?'resource.webLoading':state==='requested'?'resource.webRequestFinished':state==='waiting'?'resource.webWaiting':'resource.webFailed')}</p>
    {externalOpened&&<p role="status" className="px-3 pb-2 text-xs text-[var(--color-text-secondary)]">{translateCurrent('resource.webExternalOpened')}</p>}
    {error&&<p role="alert" className="px-3 pb-2 text-xs text-[var(--color-danger)]">{error}</p>}
    {/* load also fires for blocked cross-origin frames, so it is not proof of
        successful rendering. Keep the embedding help visible after load. */}
    <iframe ref={frame} title={resource.title} src={resource.target} sandbox="allow-scripts allow-forms allow-popups" referrerPolicy="no-referrer" onLoad={()=>complete('requested')} className="min-h-0 flex-1 border-0 bg-white"/>
  </>;
}

function MarkdownImage({src,alt,basePath,sessionId}:{src?:string;alt?:string;basePath:string;sessionId:string}) {
  useLocaleRefresh();
  const [image,setImage]=useState('');const [error,setError]=useState('');
  useEffect(()=>{let disposed=false;setImage('');setError('');if(!src)return;
    if(/^https?:\/\//i.test(src)){setImage(src);return;}
    if(/^[a-z][a-z0-9+.-]*:/i.test(src)&&!/^file:/i.test(src)&&!/^[a-z]:[\\/]/i.test(src)){setError(translateCurrent("ui.text.bd8c4fd30f10"));return;}
    const path=/^(?:[a-z]:[\\/]|[\\/]|file:)/i.test(src)?src:basePath.replace(/[\\/][^\\/]+$/,'/')+src;
    invoke<FilePreview>('read_workspace_file',{path,sessionId}).then(result=>{if(disposed)return;if(result.kind==='image')setImage(result.content);else setError(translateCurrent("ui.text.fe5390cf8a0d"));}).catch(reason=>{if(!disposed)setError(formatInvokeError(reason));});
    return()=>{disposed=true;};
  },[src,basePath,sessionId]);
  return image?<img src={image} alt={alt||''} className="max-w-full"/>:<span className="text-xs opacity-60">{error||translateCurrent("ui.text.49bbb7dc3a82", { p0: alt||'' })}</span>;
}

function ResourceIconButton({icon:Icon,label,onClick,disabled=false,pressed}:{icon:LucideIcon;label:string;onClick:()=>void;disabled?:boolean;pressed?:boolean}) {
  useLocaleRefresh();
  const id=useId();
  return <span className="resource-icon-action" tabIndex={disabled?0:undefined} aria-label={disabled?label:undefined} aria-describedby={disabled?id:undefined}>
    <button type="button" className="resource-icon-button" aria-label={label} aria-describedby={id} aria-pressed={pressed} disabled={disabled} onClick={onClick}>
      <Icon size={15} strokeWidth={1.7} aria-hidden="true"/>
    </button>
    <span className="resource-action-tooltip" id={id} role="tooltip">{label}</span>
  </span>;
}
